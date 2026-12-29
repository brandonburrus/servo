import AppKit
import ServoKit
import ServoProtocol
import SwiftUI

/// The app as a whole. There is one.
public final class AppModel {
    let desk: Desk

    public init() {
        // macOS draws text about a third heavier than its font is. It reads this once, when the
        // first text is drawn, and does not see it when it is only registered.
        UserDefaults.standard.set(0, forKey: "AppleFontSmoothing")
        let support = URL.applicationSupportDirectory.appending(path: "Servo")
        desk = Desk(folder: support)
        desk.again = { [weak self] in self?.start() }
    }

    public func start() {
        Task {
            let shell = await Shell.environment()
            guard let program = AppModel.program(in: shell.environment) else {
                return desk.fail(
                    Problem(
                        "Servo was not found",
                        hint: "Install it from getservo.dev, then open the app again."))
            }
            let version =
                Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
            desk.start(
                .init(program: program, environment: shell.environment, version: version ?? "0"),
                hasShellEnvironment: shell.isOfShell)
        }
    }

    /// The `servo` that the app carries, or else the one that the login shell finds.
    static func program(in environment: [String: String]) -> URL? {
        let files = FileManager.default
        let own = Bundle.main.bundleURL.appending(path: "Contents/Helpers/servo")
        if files.isExecutableFile(atPath: own.path) { return own }
        let folders = (environment["PATH"] ?? "").split(separator: ":").map(String.init)
        return folders.map { URL(filePath: $0).appending(path: "servo") }
            .first { files.isExecutableFile(atPath: $0.path) }
    }

    /// Ask what becomes of the sessions that work. Closing the app ends none by itself.
    public func shouldQuit() -> NSApplication.TerminateReply {
        let working = desk.working
        guard !working.isEmpty else {
            desk.leave()
            return .terminateNow
        }
        let alert = NSAlert()
        alert.messageText =
            working.count == 1
            ? "A session is still working" : "\(working.count) sessions are still working"
        let names =
            working.prefix(5).map(\.name)
            + (working.count > 5 ? ["and \(working.count - 5) more"] : [])
        alert.informativeText = names.joined(separator: "\n")
        alert.addButton(withTitle: working.count == 1 ? "Leave It Working" : "Leave Them Working")
        alert.addButton(withTitle: working.count == 1 ? "Stop It" : "Stop Them")
        alert.addButton(withTitle: "Cancel").keyEquivalent = "\u{1b}"
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            desk.leave()
            return .terminateNow
        case .alertSecondButtonReturn:
            Task {
                await desk.stop(working.map(\.id))
                desk.leave()
                NSApp.reply(toApplicationShouldTerminate: true)
            }
            return .terminateLater
        default: return .terminateCancel
        }
    }
}

public struct MainScene: Scene {
    static let window = "main"
    let model: AppModel

    public init(_ model: AppModel) { self.model = model }

    public var body: some Scene {
        WindowGroup(id: MainScene.window) {
            WindowView(desk: model.desk)
        }
        .defaultSize(width: 1080, height: 760)
        .windowToolbarStyle(.unified)
        .commands {
            SidebarCommands()
            Commands(desk: model.desk)
        }
    }
}

struct WindowView: View {
    let desk: Desk
    @State private var place: Place
    @State private var columns = NavigationSplitViewVisibility.automatic
    /// The window opens where it was left.
    @SceneStorage("session") private var last: String?

    init(desk: Desk) {
        self.desk = desk
        _place = State(initialValue: Place(desk))
    }

    var body: some View {
        ZStack {
            if desk.isLoading {
                LoadingView()
                    .frame(minWidth: 380, minHeight: 320)
                    .navigationTitle("Servo").toolbar(removing: .title)
                    .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
                    .transition(.opacity)
            } else {
                split.transition(.opacity)
            }
        }
        .animation(.easeOut(duration: 0.2), value: desk.isLoading)
        .font(.servo(13))
        .foregroundStyle(Color.ink)
        .tint(.accent)
        .focusedSceneValue(\.place, place)
        .onChange(of: desk.isListed, initial: true) { if desk.isListed { begin() } }
        .onChange(of: desk.groups.isEmpty) { _, isEmpty in
            columns = isEmpty ? .detailOnly : .automatic
        }
        .onChange(of: place.conversation?.session) { _, session in last = session?.rawValue }
        .onDisappear { place.close() }
        .onReceive(
            NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
        ) { _ in desk.readSettings() }
    }

    private var split: some View {
        NavigationSplitView(columnVisibility: $columns) {
            SidebarView(desk: desk, place: place)
                .navigationSplitViewColumnWidth(min: 200, ideal: 264, max: 400)
                .toolbar(removing: .sidebarToggle)
                .toolbar {
                    if columns != .detailOnly {
                        ToolbarItem { sidebarButton }.sharedBackgroundVisibility(.hidden)
                        ToolbarSpacer(.flexible)
                        // In one line with the button of the list below it.
                        ToolbarItem { newButton.padding(.trailing, 5) }
                            .sharedBackgroundVisibility(.hidden)
                    }
                }
        } detail: {
            detail
                .frame(minWidth: 380, minHeight: 320)
                .background(Color.base)
                .toolbar { toolbar }
                .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
        }
        .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
        .background(ClearTitleBar())
    }

    private var sidebarButton: some View {
        let isHidden = columns == .detailOnly
        return BarButton(
            name: isHidden ? "Show Sidebar" : "Hide Sidebar", icon: "sidebar.left",
            help: isHidden ? "Show the sidebar" : "Hide the sidebar", size: 26
        ) {
            withAnimation { columns = isHidden ? .automatic : .detailOnly }
        }
    }

    private var newButton: some View {
        BarButton(
            name: "New Session", icon: "plus", help: "New session (⌘N)", size: 26,
            action: place.newHere)
    }

    private func begin() {
        guard place.conversation == nil else { return }
        if desk.groups.isEmpty { columns = .detailOnly }
        if let last = last.map(Servo.SessionId.init(rawValue:)), desk.lists(last) {
            place.open(last)
        } else if let root = desk.groups.first?.id {
            place.new(in: root)
        }
        if !desk.hasShellEnvironment {
            place.conversation?.notice = Problem(
                "Your login shell didn't answer",
                hint: "Keys and tools that its startup files set are missing. Open the app again.")
        }
    }

    @ViewBuilder private var detail: some View {
        if case .failed(let problem) = desk.server.state {
            Page(
                icon: "exclamationmark.triangle", title: problem.message, text: problem.hint,
                act: "Try again", action: desk.tryAgain)
        } else if let conversation = place.conversation {
            SessionView(conversation: conversation, place: place, desk: desk).id(conversation.id)
        } else if !desk.isListed {
            // The sidebar says what went wrong.
            Color.clear
        } else {
            Page(
                icon: "folder", title: "Choose a folder to work in",
                text:
                    "Servo reads and changes files there, and asks before it does what you didn't allow.",
                act: "Choose a folder…", action: place.chooseFolder)
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        // They move here when there is no sidebar for them. On a first start there is nothing in it.
        if columns == .detailOnly, !desk.groups.isEmpty {
            ToolbarItem(placement: .navigation) {
                HStack(spacing: 0) {
                    sidebarButton
                    newButton
                }
            }
            .sharedBackgroundVisibility(.hidden)
        }
        ToolbarItemGroup(placement: .navigation) {
            Button("Back", systemImage: "chevron.left", action: place.goBack)
                .disabled(!place.canGoBack).help("Back (⌘[)").hand(place.canGoBack)
            Button("Forward", systemImage: "chevron.right", action: place.goForward)
                .disabled(!place.canGoForward).help("Forward (⌘])").hand(place.canGoForward)
        }
        if let conversation = place.conversation {
            ToolbarItem(placement: .navigation) {
                Way(desk: desk, conversation: conversation)
            }
            .sharedBackgroundVisibility(.hidden)
            if let branch = conversation.branch {
                ToolbarItem(placement: .navigation) {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.triangle.branch").font(.system(size: 12))
                        Text(branch).lineLimit(1).truncationMode(.middle)
                    }
                    .font(.servo(13)).frame(maxWidth: 200).padding(.horizontal, 10)
                    .help("The branch it works on: \(branch)")
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Branch \(branch)")
                }
            }
        }
    }
}

/// Keeps the title bar without a ground.
///
/// Where nothing scrolls below it, macOS lays a band with a line behind the title, which hiding the
/// background of the toolbar does not take away.
private struct ClearTitleBar: NSViewRepresentable {
    func makeNSView(context: Context) -> Holder { Holder() }
    func updateNSView(_ view: Holder, context: Context) {}

    final class Holder: NSView {
        private var watch: NSKeyValueObservation?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            // SwiftUI can set it again when the toolbar changes.
            watch = window?.observe(\.titlebarAppearsTransparent, options: [.initial, .new]) {
                window, _ in
                MainActor.assumeIsolated {
                    if !window.titlebarAppearsTransparent {
                        window.titlebarAppearsTransparent = true
                    }
                }
            }
        }
    }
}

/// The workspace, then the session.
private struct Way: View {
    let desk: Desk
    let conversation: Conversation

    var body: some View {
        let name = conversation.title ?? "New session"
        HStack(spacing: 7) {
            Image(systemName: "folder").foregroundStyle(Color.dim)
            Text(desk.name(ofWorkspace: conversation.root)).foregroundStyle(Color.dim)
                .layoutPriority(1)
            Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold))
                .foregroundStyle(Color.dim)
            Text(name).fontWeight(.semibold).truncationMode(.tail)
        }
        .font(.servo(13)).lineLimit(1).frame(maxWidth: 420, alignment: .leading)
        .help(name)
        .navigationTitle(name)
        .toolbar(removing: .title)
        .accessibilityElement(children: .combine)
    }
}

private struct Page: View {
    let icon: String
    let title: String
    let text: String?
    let act: String
    let action: () -> Void

    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: icon).font(.system(size: 34, weight: .light)).foregroundStyle(
                Color.dim)
            Text(title).font(.servo(20, .semibold))
            if let text {
                Text(text).font(.servo(14)).lineSpacing(3).foregroundStyle(Color.dim)
                    .multilineTextAlignment(.center).textSelection(.enabled)
            }
            Button(act, action: action).buttonStyle(CardButton(isProminent: true)).padding(.top, 6)
        }
        .frame(maxWidth: 420).padding(30)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

extension FocusedValues {
    @Entry var place: Place?
}

private struct Commands: SwiftUI.Commands {
    let desk: Desk
    @FocusedValue(\.place) private var place
    @Environment(\.openWindow) private var openWindow

    var body: some SwiftUI.Commands {
        CommandGroup(replacing: .newItem) {
            Button("New Session", systemImage: "plus") { place?.newHere() }
                .keyboardShortcut("n").disabled(place == nil)
            Button("New Window", systemImage: "macwindow.badge.plus") {
                openWindow(id: MainScene.window)
            }
            .keyboardShortcut("n", modifiers: [.command, .shift])
            Button("Open Folder…", systemImage: "folder") { place?.chooseFolder() }
                .keyboardShortcut("o").disabled(place == nil)
        }
        CommandGroup(after: .sidebar) { TerminalToggle(desk: desk) }
        CommandMenu("Session") {
            Button("Back", systemImage: "chevron.left") { place?.goBack() }
                .keyboardShortcut("[").disabled(place?.canGoBack != true)
            Button("Forward", systemImage: "chevron.right") { place?.goForward() }
                .keyboardShortcut("]").disabled(place?.canGoForward != true)
            Divider()
            Button("Go to the Question", systemImage: "questionmark.bubble") { place?.goToCard() }
                .keyboardShortcut("j").disabled(place?.conversation?.asks.isEmpty != false)
            Button("Go to the End", systemImage: "arrow.down.to.line") { place?.reading.goToEnd() }
                .keyboardShortcut(.downArrow, modifiers: [.command, .option])
                .disabled(place?.conversation == nil)
            Divider()
            Button("Stop", systemImage: "stop.circle") { place?.conversation?.stop() }
                .keyboardShortcut(".").disabled(place?.conversation?.isWorking != true)
        }
    }
}
