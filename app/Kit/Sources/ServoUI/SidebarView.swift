import AppKit
import ServoKit
import ServoProtocol
import SwiftUI

/// Every session: what waits for the owner first, and then the others by workspace.
struct SidebarView: View {
    let desk: Desk
    let place: Place
    @AppStorage("closedWorkspaces") private var closed = ""
    @State private var isMenuOpen = false
    @FocusState private var isFocused: Bool
    /// Where the menu begins, and where the sidebar does, in the window.
    @State private var menuTop: CGFloat = 0
    @State private var top: CGFloat = 0

    var body: some View {
        // Not a `List`, which sets the size of its text and rows by the system's icon size.
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 1) { rows }
                    .padding(.horizontal, 8).padding(.bottom, 12)
            }
            .onChange(of: place.conversation?.session) { _, id in
                if let id { scroll.scrollTo(id) }
            }
        }
        .font(.servo(13))
        .focusable().focusEffectDisabled().focused($isFocused)
        .onMoveCommand(perform: move)
        .onHover { desk.holdsOrder = $0 }
        .accessibilityElement(children: .contain).accessibilityLabel("Sessions")
        .onGeometryChange(for: CGFloat.self) {
            $0.frame(in: .global).minY
        } action: {
            top = $0
        }
        .overlay(alignment: .topTrailing) {
            if isMenuOpen {
                DropMenu(
                    name: "What the sidebar shows",
                    choices: [
                        Choice(
                            id: "terminal", name: "Terminal Sessions", icon: .symbol("terminal"),
                            head: "Show", isOn: desk.showsTerminal
                        ) { desk.showsTerminal.toggle() }
                    ], corner: .topTrailing
                ) {
                    isMenuOpen = false
                }
                .frame(width: 190).padding(.trailing, 10).offset(y: menuTop - top + 4)
            }
        }
        .overlay {
            if let problem = desk.problem, !desk.isListed {
                Text(problem.message).font(.servo(13)).foregroundStyle(Color.dim).padding()
            }
        }
    }

    @ViewBuilder private var rows: some View {
        if !desk.lists.waiting.isEmpty {
            head("Needs you", hasMenu: true)
            ForEach(desk.lists.waiting) { item in
                row(item, workspace: desk.name(ofWorkspace: item.root))
            }
        }
        head("Sessions", hasMenu: desk.lists.waiting.isEmpty)
            .padding(.top, desk.lists.waiting.isEmpty ? 0 : 14)
        ForEach(desk.groups) { group in
            GroupHead(group: group, isOpen: isOpen(group.id)) {
                toggle(group.id)
            } add: {
                place.new(in: group.id)
            }
            .contextMenu { menu(of: group) }
            if isOpen(group.id) {
                ForEach(group.items) { row($0) }
                if group.items.isEmpty {
                    Text(empty(group)).foregroundStyle(Color.dim)
                        .padding(.leading, SidebarView.indent)
                        .frame(height: SidebarView.rowHeight)
                }
                if group.more > 0 || desk.isWhole(group.id) && group.items.count > 10 {
                    Button(group.more > 0 ? "Show \(group.more) more" : "Show fewer") {
                        desk.toggleWhole(group.id)
                    }
                    .buttonStyle(WordButton()).padding(.leading, SidebarView.indent)
                    .frame(height: SidebarView.rowHeight)
                }
            }
        }
    }

    fileprivate static let rowHeight: CGFloat = 30
    /// Where the names begin: after the icon of a workspace.
    fileprivate static let indent: CGFloat = 33

    private func row(_ item: Sidebar.Item, workspace: String? = nil) -> some View {
        ItemRow(
            item: item, workspace: workspace, isChosen: item.id == place.conversation?.session
        ) {
            isFocused = true
            place.open(item.id)
        }
        .id(item.id)
    }

    /// The arrows go from session to session.
    private func move(_ way: MoveCommandDirection) {
        let all = desk.lists.waiting + desk.groups.filter { isOpen($0.id) }.flatMap(\.items)
        guard way == .up || way == .down, !all.isEmpty else { return }
        let now = place.conversation?.session
        guard let at = all.firstIndex(where: { $0.id == now }) else { return place.open(all[0].id) }
        place.open(all[min(max(at + (way == .down ? 1 : -1), 0), all.count - 1)].id)
    }

    /// The name of a part, the first one with the menu for all of them.
    private func head(_ name: String, hasMenu: Bool) -> some View {
        HStack {
            Text(name).font(.servo(12, .semibold)).foregroundStyle(Color.dim)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            if hasMenu {
                Button {
                    isMenuOpen.toggle()
                } label: {
                    Image(systemName: "line.3.horizontal.decrease").font(.system(size: 13))
                }
                .buttonStyle(IconButton(isOn: isMenuOpen))
                .onGeometryChange(for: CGFloat.self) {
                    $0.frame(in: .global).maxY
                } action: {
                    menuTop = $0
                }
                .help("What the sidebar shows").accessibilityLabel("What the sidebar shows")
            }
        }
        .padding(.leading, 9).padding(.trailing, 4).frame(height: 26)
    }

    @ViewBuilder private func menu(of group: Sidebar.Group) -> some View {
        if !group.isMissing {
            Button("New Session", systemImage: "plus") { place.new(in: group.id) }
            Button("Show in Finder", systemImage: "folder") {
                NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: group.id)])
            }
            Divider()
        }
        Button("Remove from Sidebar", systemImage: "minus.circle") {
            desk.remove(workspace: group.id)
        }
    }

    private func empty(_ group: Sidebar.Group) -> String {
        switch group.waiting {
        case 0: "No sessions yet"
        case 1: "1 needs you"
        case let many: "\(many) need you"
        }
    }

    private var closedRoots: [String] { closed.split(separator: "\n").map(String.init) }
    private func isOpen(_ root: String) -> Bool { !closedRoots.contains(root) }

    private func toggle(_ root: String) {
        let now = closedRoots
        closed = (now.contains(root) ? now.filter { $0 != root } : now + [root])
            .joined(separator: "\n")
    }
}

/// Whether the sessions that a terminal started are listed too.
struct TerminalToggle: View {
    let desk: Desk

    var body: some View {
        Toggle(
            "Terminal Sessions", systemImage: "terminal",
            isOn: Binding {
                desk.showsTerminal
            } set: {
                desk.showsTerminal = $0
            })
    }
}

private struct GroupHead: View {
    let group: Sidebar.Group
    let isOpen: Bool
    let toggle: () -> Void
    let add: () -> Void
    @State private var isOver = false

    var body: some View {
        HStack(spacing: 4) {
            Button(action: toggle) {
                HStack(spacing: 8) {
                    Image(
                        systemName: isOver ? (isOpen ? "chevron.down" : "chevron.right") : "folder"
                    )
                    .font(.system(size: isOver ? 9 : 12, weight: .medium))
                    .foregroundStyle(Color.dim).frame(width: 16)
                    Text(group.name).font(.servo(13, .semibold)).lineLimit(1)
                        .truncationMode(.tail)
                    Spacer(minLength: 0)
                }
                .padding(.leading, 9).frame(maxHeight: .infinity).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(isOpen ? "Open" : "Closed")
            if !group.isMissing {
                Button("New session in \(group.name)", systemImage: "plus", action: add)
                    .labelStyle(.iconOnly).font(.system(size: 12, weight: .medium))
                    .buttonStyle(IconButton(isOn: false))
                    .opacity(isOver ? 1 : 0)
                    .help("New session")
            }
        }
        .padding(.trailing, 4)
        .frame(height: SidebarView.rowHeight)
        .background(isOver ? Color.over : .clear, in: .rect(cornerRadius: 8))
        .opacity(group.isMissing ? 0.6 : 1)
        .onHover { isOver = $0 }
        .hand()
        .help(group.isMissing ? "\(group.id) is not there any more" : short(group.id))
    }
}

/// A small button that is only an icon.
private struct IconButton: ButtonStyle {
    let isOn: Bool
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(isOver || isOn ? Color.ink : .dim)
            .frame(width: 24, height: 24)
            .background(isOn ? Color.chip : isOver ? .over : .clear, in: .circle)
            .contentShape(.circle)
            .onHover { isOver = $0 }
            .hand()
    }
}

private struct ItemRow: View {
    let item: Sidebar.Item
    /// The workspace, for a row that does not stand under it.
    var workspace: String?
    let isChosen: Bool
    let open: () -> Void
    @State private var isOver = false
    @Environment(\.accessibilityReduceMotion) private var isStill

    var body: some View {
        let name = workspace.map { "\(item.name), in \($0)" } ?? item.name
        Button(action: open) {
            HStack(spacing: 8) {
                if workspace != nil {
                    Image(systemName: "folder").font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Color.dim).frame(width: 16)
                }
                VStack(alignment: .leading, spacing: 1) {
                    SlidingTitle(text: item.name, isOver: isOver)
                    if item.mark == .needsYou, let line = item.line {
                        Text(line).font(.servo(12)).foregroundStyle(Color.need).lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
                MarkView(mark: item.mark)
            }
            .padding(.leading, workspace == nil ? SidebarView.indent : 9).padding(.trailing, 10)
            .padding(.vertical, 5).frame(minHeight: SidebarView.rowHeight)
            .background(
                isChosen ? Color.chip : isOver ? .over : .clear, in: .rect(cornerRadius: 8)
            )
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .onHover { isOver = $0 }
        .hand()
        .help(workspace ?? (isStill ? item.name : ""))
        .accessibilityLabel(name)
        .accessibilityValue(MarkView.words(item.mark))
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}

/// One line that fades out where there is no room for more, and slides by under the pointer.
private struct SlidingTitle: View {
    let text: String
    let isOver: Bool
    @State private var width: CGFloat = 0
    @State private var room: CGFloat = 0
    @State private var isSliding = false
    @Environment(\.accessibilityReduceMotion) private var isStill

    /// Between the end of the text and where it begins again.
    private static let gap: CGFloat = 36
    private var isLong: Bool { width > room + 0.5 }

    var body: some View {
        Text(text).lineLimit(1).opacity(0).frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self, of: \.size.width) { room = $0 }
            .overlay(alignment: .leading) {
                HStack(spacing: SlidingTitle.gap) {
                    Text(text).fixedSize()
                        .onGeometryChange(for: CGFloat.self, of: \.size.width) { width = $0 }
                    if isLong, isOver { Text(text).fixedSize() }
                }
                .offset(x: isSliding ? -(width + SlidingTitle.gap) : 0)
            }
            .mask {
                // A little room at the left, so that only what slides out fades there.
                HStack(spacing: 0) {
                    LinearGradient(
                        colors: [.clear, .black], startPoint: .leading, endPoint: .trailing
                    )
                    .frame(width: 10)
                    Color.black
                    LinearGradient(
                        colors: [.black, .clear], startPoint: .leading, endPoint: .trailing
                    )
                    .frame(width: isLong ? 28 : 0)
                }
                .padding(.leading, -10)
            }
            .onChange(of: isOver && isLong && !isStill) { _, slides in
                guard slides else {
                    return withAnimation(.easeOut(duration: 0.2)) { isSliding = false }
                }
                // It waits at the start of each round, which is there to be read.
                withAnimation(
                    .linear(duration: (width + SlidingTitle.gap) / 45).delay(0.6)
                        .repeatForever(autoreverses: false)
                ) {
                    isSliding = true
                }
            }
    }
}

private struct Dot: View {
    var body: some View { Circle().fill(Color.need).frame(width: 7, height: 7) }
}

private struct MarkView: View {
    let mark: Sidebar.Mark?

    var body: some View {
        switch mark {
        case .needsYou: Dot().frame(width: 14)
        case .working: SpinnerView().frame(width: 13, height: 13)
        case .finished: symbol("checkmark", .okay)
        case .failed: symbol("xmark", .bad)
        case nil: EmptyView()
        }
    }

    private func symbol(_ name: String, _ color: Color) -> some View {
        Image(systemName: name).font(.system(size: 11, weight: .semibold)).foregroundStyle(color)
            .frame(width: 14)
    }

    static func words(_ mark: Sidebar.Mark?) -> String {
        switch mark {
        case .needsYou: "Needs you"
        case .working: "Working"
        case .finished: "Finished"
        case .failed: "Failed"
        case nil: ""
        }
    }
}

struct SpinnerView: NSViewRepresentable {
    func makeNSView(context: Context) -> Spinner { Spinner() }
    func updateNSView(_ view: Spinner, context: Context) {}
}
