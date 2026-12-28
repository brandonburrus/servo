import AppKit
import SwiftUI

/// One line of a menu that Servo draws itself.
struct Choice: Identifiable {
    enum Icon {
        case symbol(String)
        /// The logo of a provider.
        case logo(String)
        /// Bars like those of a signal, up to this part of them.
        case bars(Double)
    }

    var id: String
    var name: String
    var icon: Icon
    /// What it does, below its name.
    var about: String?
    /// The name of the part that begins with it.
    var head: String?
    /// Whether a line stands above it.
    var isApart = false
    var isOn = false
    let pick: () -> Void
}

/// A menu that Servo draws itself, for choices with their own icons and with what they do.
///
/// The keyboard stays where it was. The arrows, `Return`, and `Esc` go to the menu while it is
/// there, and a click beside it only closes it.
struct DropMenu: View {
    let name: String
    let choices: [Choice]
    /// Where it grows from.
    let corner: UnitPoint
    let close: () -> Void
    @State private var at: Int?
    @State private var isThere = false
    @Environment(\.accessibilityReduceMotion) private var isStill

    /// More than these scroll.
    private static let most = 12

    var body: some View {
        Group {
            if choices.count > DropMenu.most {
                ScrollViewReader { scroll in
                    ScrollView { rows }.frame(height: 390)
                        .onAppear { scroll.scrollTo(choices.first(where: \.isOn)?.id) }
                }
            } else {
                rows.fixedSize(horizontal: false, vertical: true)
            }
        }
        .background(Watcher(key: press, leave: close))
        .background(Color(nsColor: Look.menu), in: .rect(cornerRadius: 16))
        .overlay {
            RoundedRectangle(cornerRadius: 16)
                .strokeBorder(Color(nsColor: Look.rim), lineWidth: 0.75).allowsHitTesting(false)
        }
        .shadow(color: Color(nsColor: Look.shade), radius: 14, y: 8)
        .scaleEffect(isThere || isStill ? 1 : 0.92, anchor: corner)
        .opacity(isThere ? 1 : 0)
        .onAppear { withAnimation(.smooth(duration: 0.16)) { isThere = true } }
        .foregroundStyle(Color.ink)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(name).accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape, close)
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(choices.enumerated()), id: \.element.id) { index, choice in
                if choice.isApart {
                    Color.hair.frame(height: 1).padding(.horizontal, 10).padding(.vertical, 5)
                }
                if let head = choice.head {
                    Text(head).font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Color.dim).frame(height: 16)
                        .padding(.top, index == 0 ? 4 : 10).padding(.bottom, 4)
                        .padding(.horizontal, 10).accessibilityAddTraits(.isHeader)
                }
                Button {
                    pick(index)
                } label: {
                    ChoiceRow(choice: choice, isAt: at == index)
                }
                .buttonStyle(.plain)
                .onHover { if $0 { at = index } else if at == index { at = nil } }
                .accessibilityAddTraits(choice.isOn ? .isSelected : [])
            }
        }
        .padding(6)
    }

    private func pick(_ index: Int) {
        close()
        choices[index].pick()
    }

    /// Whether the menu took the key.
    private func press(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.isDisjoint(with: [.command, .control, .option]) else {
            close()
            return false
        }
        switch Int(event.keyCode) {
        case 125: move(1)
        case 126: move(-1)
        case 36, 49, 76: if let at { pick(at) } else { close() }
        case 48, 53: close()
        default:
            close()
            return false
        }
        return true
    }

    private func move(_ by: Int) {
        guard let from = at ?? choices.firstIndex(where: \.isOn) else {
            at = by > 0 ? 0 : choices.count - 1
            return
        }
        at = min(max(from + by, 0), choices.count - 1)
    }
}

private struct ChoiceRow: View {
    let choice: Choice
    let isAt: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            // The icon and the mark are in the middle of the first line, however many follow.
            icon.frame(width: 16, height: 18).foregroundStyle(Color.dim).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(choice.name).font(.system(size: 13)).lineLimit(1).truncationMode(.middle)
                    .frame(height: 18)
                if let about = choice.about {
                    Text(about).font(.system(size: 12.5)).foregroundStyle(Color.dim)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold))
                .frame(height: 18).opacity(choice.isOn ? 1 : 0).accessibilityHidden(true)
        }
        .padding(.horizontal, 9).padding(.vertical, choice.about == nil ? 6 : 8)
        .background(isAt ? Color.chip : .clear, in: .rect(cornerRadius: 10))
        .contentShape(.rect)
    }

    @ViewBuilder private var icon: some View {
        switch choice.icon {
        case .symbol(let name): Image(systemName: name).font(.system(size: 13.5))
        case .logo(let provider): Logo(provider: provider)
        case .bars(let part): Bars(part: part)
        }
    }
}

private struct Bars: View {
    let part: Double

    var body: some View {
        let lit = Int((part * 4).rounded(.up))
        HStack(alignment: .bottom, spacing: 2) {
            ForEach(1..<5) { bar in
                Capsule().frame(width: 2, height: CGFloat(bar) * 3)
                    .opacity(bar <= lit ? 1 : 0.28)
            }
        }
    }
}

/// Gets the keys and clicks of the window while a menu is there.
private struct Watcher: NSViewRepresentable {
    let key: (NSEvent) -> Bool
    let leave: () -> Void

    func makeNSView(context: Context) -> WatcherView { WatcherView() }

    func updateNSView(_ view: WatcherView, context: Context) {
        view.key = key
        view.leave = leave
    }

    static func dismantleNSView(_ view: WatcherView, coordinator: ()) { view.stop() }
}

private final class WatcherView: NSView {
    var key: ((NSEvent) -> Bool)?
    var leave: (() -> Void)?
    private var monitor: Any?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        stop()
        guard let window else { return }
        monitor = NSEvent.addLocalMonitorForEvents(
            matching: [.leftMouseDown, .rightMouseDown, .keyDown]
        ) { [weak self] event in
            guard let self else { return event }
            return self.takes(event) ? nil : event
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(left), name: NSWindow.didResignKeyNotification,
            object: window)
    }

    func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        NotificationCenter.default.removeObserver(self)
    }

    @objc private func left() { leave?() }

    private func takes(_ event: NSEvent) -> Bool {
        guard event.window === window else { return false }
        if event.type == .keyDown { return key?(event) ?? false }
        guard !bounds.contains(convert(event.locationInWindow, from: nil)) else { return false }
        leave?()
        return true
    }
}
