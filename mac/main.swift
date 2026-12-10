// Keymeleon for macOS: a menu bar agent that selects the input source (keyboard layout)
// matching the physical keyboard you are typing on. Same idea as the Windows version:
//   * IOHIDManager tells us which keyboard each key press comes from.
//   * When you change input source by hand, we remember "this keyboard → that input source".
//   * Typing on (or plugging in, e.g. via the monitor's KVM) a remembered keyboard switches automatically.
//   * Apps can't drag their own remembered input source back in: we re-apply ours on app switch.
//   * Keys injected by remote-desktop software (Parsec) count as their own "keyboard".
//
// Needs the "Input Monitoring" permission (macOS asks on first run).

import Carbon
import Cocoa
import IOKit.hid

let injectedKey = "injected"
let injectedName = "Remote / injected input (Parsec, ...)"
let defaultsKey = "keyboards"

func now() -> TimeInterval { ProcessInfo.processInfo.systemUptime }

struct Mapping {
    var sourceID: String
    var name: String
}

// MARK: - Input sources (Text Input Sources API)

enum InputSources {
    static func all() -> [TISInputSource] {
        let filter = [
            kTISPropertyInputSourceCategory as String: kTISCategoryKeyboardInputSource as String,
            kTISPropertyInputSourceIsSelectCapable as String: true,
        ] as CFDictionary
        guard let list = TISCreateInputSourceList(filter, false)?.takeRetainedValue() else { return [] }
        return (list as NSArray).map { $0 as! TISInputSource }
    }

    static func string(_ source: TISInputSource, _ key: CFString) -> String? {
        guard let ptr = TISGetInputSourceProperty(source, key) else { return nil }
        return Unmanaged<CFString>.fromOpaque(ptr).takeUnretainedValue() as String
    }

    static func id(_ source: TISInputSource) -> String { string(source, kTISPropertyInputSourceID) ?? "" }
    static func name(_ source: TISInputSource) -> String { string(source, kTISPropertyLocalizedName) ?? id(source) }

    static func currentID() -> String { id(TISCopyCurrentKeyboardInputSource().takeRetainedValue()) }
    static func find(_ id: String) -> TISInputSource? { all().first { self.id($0) == id } }
}

// MARK: - C callbacks (must not capture anything; the Agent is passed through `context`)

let hidValueCallback: IOHIDValueCallback = { context, _, _, value in
    let element = IOHIDValueGetElement(value)
    // Keyboard page (7), real keys (4...0xE7), pressed (1).
    guard IOHIDElementGetUsagePage(element) == 7,
          (4...0xE7).contains(IOHIDElementGetUsage(element)),
          IOHIDValueGetIntegerValue(value) == 1,
          let context else { return }
    let agent = Unmanaged<Agent>.fromOpaque(context).takeUnretainedValue()
    agent.onHIDKey(IOHIDElementGetDevice(element))
}

let hidArrivalCallback: IOHIDDeviceCallback = { context, _, _, device in
    guard let context else { return }
    Unmanaged<Agent>.fromOpaque(context).takeUnretainedValue().onArrival(device)
}

let tapCallback: CGEventTapCallBack = { _, type, event, context in
    if let context {
        let agent = Unmanaged<Agent>.fromOpaque(context).takeUnretainedValue()
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            agent.reenableTap()
        } else if type == .keyDown && event.getIntegerValueField(.keyboardEventAutorepeat) == 0 {
            agent.onAnyKeyDown()
        }
    }
    return Unmanaged.passUnretained(event)
}

// MARK: - Agent

final class Agent: NSObject, NSMenuDelegate {
    var mappings: [String: Mapping] = [:]
    var names: [String: String] = [:]
    var currentDevice: String?
    var desiredID: String?
    var paused = false

    private var pending: (id: String, at: TimeInterval)?
    private var lastActivation: TimeInterval = 0
    private var lastPhysical: TimeInterval?
    private var lastHIDKey: TimeInterval = 0
    private let started = now()
    private var hidOpen = false
    private var tap: CFMachPort?
    private var askedForAccess = false
    private let statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    /// The chameleon from Contents/Resources (drawn by icons/make-icons.ps1). A template image is
    /// black plus transparency, which macOS recolours for light and dark menu bars.
    private lazy var icon: NSImage? = {
        guard let image = Bundle.main.image(forResource: "MenuBarIcon") else { return nil }
        image.size = NSSize(width: 18, height: 18)
        image.isTemplate = true
        return image
    }()
    /// Shown briefly next to the icon after a keyboard was learned.
    private var badge: String?
    private lazy var manager = IOHIDManagerCreate(kCFAllocatorDefault, IOOptionBits(kIOHIDOptionsTypeNone))
    private var selfPtr: UnsafeMutableRawPointer { Unmanaged.passUnretained(self).toOpaque() }

    func start() {
        load()
        desiredID = InputSources.currentID()
        let menu = NSMenu()
        menu.delegate = self
        statusItem.menu = menu
        updateStatus()

        DistributedNotificationCenter.default().addObserver(
            self, selector: #selector(inputSourceChanged),
            name: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String),
            object: nil, suspensionBehavior: .deliverImmediately)
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(appActivated),
            name: NSWorkspace.didActivateApplicationNotification, object: nil)

        IOHIDManagerSetDeviceMatching(manager, [kIOHIDDeviceUsagePageKey: 1, kIOHIDDeviceUsageKey: 6] as CFDictionary)
        IOHIDManagerRegisterInputValueCallback(manager, hidValueCallback, selfPtr)
        IOHIDManagerRegisterDeviceMatchingCallback(manager, hidArrivalCallback, selfPtr)
        IOHIDManagerScheduleWithRunLoop(manager, CFRunLoopGetMain(), CFRunLoopMode.defaultMode.rawValue)
        connect()
    }

    /// Open the keyboards and the event tap; retry until Input Monitoring has been granted.
    private func connect() {
        if !hidOpen {
            hidOpen = IOHIDManagerOpen(manager, IOOptionBits(kIOHIDOptionsTypeNone)) == kIOReturnSuccess
        }
        if tap == nil { createTap() }
        if !hidOpen || tap == nil {
            if !askedForAccess {
                askedForAccess = true
                _ = IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in self?.connect() }
        }
        updateStatus()
    }

    private func createTap() {
        let mask = CGEventMask(1 << CGEventType.keyDown.rawValue)
        guard let t = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .listenOnly,
                                        eventsOfInterest: mask, callback: tapCallback, userInfo: selfPtr) else { return }
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, t, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: t, enable: true)
        tap = t
    }

    func reenableTap() { if let tap { CGEvent.tapEnable(tap: tap, enable: true) } }

    // MARK: Keyboards

    private func describe(_ device: IOHIDDevice) -> (key: String, name: String) {
        let vid = IOHIDDeviceGetProperty(device, kIOHIDVendorIDKey as CFString) as? Int
        let pid = IOHIDDeviceGetProperty(device, kIOHIDProductIDKey as CFString) as? Int
        let name = IOHIDDeviceGetProperty(device, kIOHIDProductKey as CFString) as? String ?? "Keyboard"
        if let vid, let pid, vid != 0 {
            return (String(format: "VID_%04X&PID_%04X", vid, pid), name)
        }
        return ("NAME_" + name, name)
    }

    func onHIDKey(_ device: IOHIDDevice) {
        lastHIDKey = now()
        let d = describe(device)
        onKey(device: d.key, name: d.name)
    }

    /// Every key press passes the event tap, including ones injected by software. If no physical
    /// keyboard reported a key around the same time, the key was injected (e.g. by Parsec).
    func onAnyKeyDown() {
        let t = now()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
            guard let self, self.lastHIDKey < t - 0.3 else { return }
            self.onKey(device: injectedKey, name: injectedName)
        }
    }

    func onKey(device: String, name: String) {
        names[device] = name
        if device == injectedKey {
            // Someone is typing locally: probably autotype from a password manager, not Parsec.
            if let p = lastPhysical, now() - p < 30 { return }
        } else {
            lastPhysical = now()
        }
        guard device != currentDevice else { return }
        currentDevice = device
        if let m = mappings[device] { switchTo(m.sourceID) }
    }

    func onArrival(_ device: IOHIDDevice) {
        guard now() - started > 3 else { return } // initial list of already-connected keyboards
        let d = describe(device)
        names[d.key] = d.name
        guard let m = mappings[d.key] else { return }
        currentDevice = d.key
        switchTo(m.sourceID)
    }

    // MARK: Switching and learning

    func switchTo(_ id: String) {
        desiredID = id
        updateStatus()
        guard !paused, InputSources.currentID() != id, let source = InputSources.find(id) else { return }
        pending = (id, now())
        TISSelectInputSource(source)
    }

    @objc func inputSourceChanged() {
        let current = InputSources.currentID()
        defer { updateStatus() }
        if let p = pending, now() - p.at < 1.5 {
            if p.id == current { pending = nil }
            return // our own change
        }
        pending = nil
        if paused { return }
        if now() - lastActivation < 0.8 {
            // An app just brought back its own remembered input source: put ours back.
            if let d = desiredID, d != current {
                DispatchQueue.main.async { self.switchTo(d) }
            }
            return
        }
        // The user switched by hand: remember it for the keyboard they are typing on.
        desiredID = current
        guard let dev = currentDevice, mappings[dev]?.sourceID != current else { return }
        mappings[dev] = Mapping(sourceID: current, name: names[dev] ?? dev)
        save()
        flash()
    }

    @objc func appActivated() {
        lastActivation = now()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in
            guard let self, !self.paused, let d = self.desiredID, InputSources.currentID() != d else { return }
            self.switchTo(d)
        }
    }

    // MARK: Persistence

    private func load() {
        let raw = UserDefaults.standard.dictionary(forKey: defaultsKey) as? [String: [String]] ?? [:]
        mappings = raw.compactMapValues { $0.count == 2 ? Mapping(sourceID: $0[0], name: $0[1]) : nil }
    }

    private func save() {
        UserDefaults.standard.set(mappings.mapValues { [$0.sourceID, $0.name] }, forKey: defaultsKey)
    }

    // MARK: Menu bar

    func updateStatus() {
        guard let button = statusItem.button else { return }
        button.image = icon
        button.imagePosition = .imageLeft
        button.appearsDisabled = paused // dimmed while paused
        // Text only when something needs attention; 🦎 stands in if the icon file is missing.
        let parts = [icon == nil ? "🦎" : nil, hidOpen ? nil : "⚠︎", badge].compactMap { $0 }
        button.title = parts.isEmpty ? "" : (icon == nil ? "" : " ") + parts.joined(separator: " ")
        let source = desiredID.flatMap(InputSources.find).map(InputSources.name) ?? "unknown"
        button.toolTip = paused ? "Keymeleon (paused)" : "Keymeleon: \(source)"
    }

    private func flash() {
        badge = "✓"
        updateStatus()
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in
            self?.badge = nil
            self?.updateStatus()
        }
    }

    private func item(_ title: String, _ action: Selector?, _ object: Any? = nil) -> NSMenuItem {
        let i = NSMenuItem(title: title, action: action, keyEquivalent: "")
        i.target = self
        i.representedObject = object
        return i
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        if !hidOpen {
            menu.addItem(item("Needs Input Monitoring permission…", #selector(openPrivacy)))
            menu.addItem(.separator())
        }
        let header = currentDevice.map { "Typing on: " + (names[$0] ?? mappings[$0]?.name ?? $0) }
            ?? "Press a key so I can see your keyboard"
        menu.addItem(item(header, nil))

        let layouts = NSMenu()
        let mapped = currentDevice.flatMap { mappings[$0]?.sourceID }
        for source in InputSources.all() {
            let i = item(InputSources.name(source), #selector(assign(_:)), InputSources.id(source))
            i.state = InputSources.id(source) == mapped ? .on : .off
            layouts.addItem(i)
        }
        let layoutItem = item("Layout for this keyboard", nil)
        layoutItem.submenu = currentDevice == nil ? nil : layouts
        menu.addItem(layoutItem)

        let remembered = NSMenu()
        if mappings.isEmpty {
            remembered.addItem(item("Nothing yet: switch input source once per keyboard", nil))
        }
        for (key, m) in mappings.sorted(by: { $0.value.name < $1.value.name }) {
            let source = InputSources.find(m.sourceID).map(InputSources.name) ?? m.sourceID
            remembered.addItem(item("Forget \(m.name) → \(source)", #selector(forget(_:)), key))
        }
        let rememberedItem = item("Remembered keyboards", nil)
        rememberedItem.submenu = remembered
        menu.addItem(rememberedItem)

        menu.addItem(.separator())
        let pause = item("Pause", #selector(togglePause))
        pause.state = paused ? .on : .off
        menu.addItem(pause)
        menu.addItem(item("Quit Keymeleon", #selector(quit)))
    }

    @objc func assign(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String, let dev = currentDevice else { return }
        mappings[dev] = Mapping(sourceID: id, name: names[dev] ?? dev)
        save()
        switchTo(id)
    }

    @objc func forget(_ sender: NSMenuItem) {
        guard let key = sender.representedObject as? String else { return }
        mappings.removeValue(forKey: key)
        save()
    }

    @objc func togglePause() { paused.toggle(); updateStatus() }

    @objc func openPrivacy() {
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")!)
    }

    @objc func quit() { NSApp.terminate(nil) }
}

// MARK: - Entry point

let app = NSApplication.shared
app.setActivationPolicy(.accessory) // menu bar only, no Dock icon
let agent = Agent()
agent.start()
app.run()
