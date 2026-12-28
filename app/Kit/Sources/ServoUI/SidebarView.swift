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
    /// Where the menu begins, and where the sidebar does, in the window.
    @State private var menuTop: CGFloat = 0
    @State private var top: CGFloat = 0

    var body: some View {
        List(selection: chosen) {
            if !desk.lists.waiting.isEmpty {
                head("Needs you", hasMenu: true)
                ForEach(desk.lists.waiting) { item in
                    ItemRow(item: item, workspace: desk.name(ofWorkspace: item.root)).tag(item.id)
                }
            }
            head("Sessions", hasMenu: desk.lists.waiting.isEmpty)
                // Room below what waits. A row of its own would be as high as any other.
                .padding(.top, desk.lists.waiting.isEmpty ? 0 : 16)
            ForEach(desk.groups) { group in
                GroupHead(group: group, isOpen: isOpen(group.id)) {
                    toggle(group.id)
                } add: {
                    place.new(in: group.id)
                }
                .selectionDisabled()
                .contextMenu { menu(of: group) }
                if isOpen(group.id) {
                    ForEach(group.items) { item in
                        ItemRow(item: item).tag(item.id)
                    }
                    if group.items.isEmpty {
                        Text(empty(group)).foregroundStyle(Color.dim)
                            .font(.system(size: 13)).padding(.leading, 25).selectionDisabled()
                    }
                    if group.more > 0 || desk.isWhole(group.id) && group.items.count > 10 {
                        Button(group.more > 0 ? "Show \(group.more) more" : "Show fewer") {
                            desk.toggleWhole(group.id)
                        }
                        .buttonStyle(.plain).font(.system(size: 13)).foregroundStyle(Color.dim)
                        .padding(.leading, 25).selectionDisabled()
                    }
                }
            }
        }
        .listStyle(.sidebar)
        .onHover { desk.holdsOrder = $0 }
        .accessibilityLabel("Sessions")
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
                Text(problem.message).font(.system(size: 13)).foregroundStyle(Color.dim).padding()
            }
        }
    }

    /// The name of a part, the first one with the menu for all of them.
    private func head(_ name: String, hasMenu: Bool) -> some View {
        HStack {
            Text(name).font(.system(size: 12, weight: .semibold)).foregroundStyle(Color.dim)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            if hasMenu {
                Button {
                    isMenuOpen.toggle()
                } label: {
                    Image(systemName: "line.3.horizontal.decrease").font(.system(size: 13))
                        .foregroundStyle(Color.ink).frame(width: 20, height: 20)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .onGeometryChange(for: CGFloat.self) {
                    $0.frame(in: .global).maxY
                } action: {
                    menuTop = $0
                }
                .help("What the sidebar shows").accessibilityLabel("What the sidebar shows")
            }
        }
        .frame(height: 20).selectionDisabled()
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

    private var chosen: Binding<Servo.SessionId?> {
        Binding {
            place.conversation?.session
        } set: { id in
            if let id { place.open(id) }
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
        HStack(spacing: 9) {
            Button(action: toggle) {
                HStack(spacing: 9) {
                    Image(
                        systemName: isOver ? (isOpen ? "chevron.down" : "chevron.right") : "folder"
                    )
                    .font(.system(size: isOver ? 10 : 13, weight: .medium))
                    .foregroundStyle(Color.dim).frame(width: 16)
                    Text(group.name).fontWeight(.semibold).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 0)
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(isOpen ? "Open" : "Closed")
            if !group.isMissing {
                Button("New session in \(group.name)", systemImage: "plus", action: add)
                    .labelStyle(.iconOnly).buttonStyle(.plain).foregroundStyle(Color.dim)
                    .opacity(isOver ? 1 : 0)
                    .help("New session")
            }
        }
        .font(.system(size: 13))
        .frame(height: 24)
        .opacity(group.isMissing ? 0.6 : 1)
        .onHover { isOver = $0 }
        .help(group.isMissing ? "\(group.id) is not there any more" : short(group.id))
    }
}

private struct ItemRow: View {
    let item: Sidebar.Item
    /// The workspace, for a row that does not stand under it.
    var workspace: String?

    var body: some View {
        HStack(spacing: 9) {
            if workspace != nil {
                Image(systemName: "folder").font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Color.dim).frame(width: 16)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).lineLimit(1).truncationMode(.middle)
                if item.mark == .needsYou, let line = item.line {
                    Text(line).font(.system(size: 12)).foregroundStyle(Color.need).lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            MarkView(mark: item.mark)
        }
        .font(.system(size: 13))
        .padding(.leading, workspace == nil ? 25 : 0)
        .frame(minHeight: 24)
        .help(workspace.map { "\(item.name), in \($0)" } ?? item.name)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(workspace.map { "\(item.name), in \($0)" } ?? item.name)
        .accessibilityValue(MarkView.words(item.mark))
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
