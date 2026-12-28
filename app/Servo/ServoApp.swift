import AppKit
import ServoUI
import SwiftUI

@main struct ServoApp: App {
    @NSApplicationDelegateAdaptor(Delegate.self) private var delegate

    var body: some Scene { MainScene(delegate.model) }
}

final class Delegate: NSObject, NSApplicationDelegate {
    let model = AppModel()

    func applicationDidFinishLaunching(_ note: Notification) { model.start() }
    func applicationShouldTerminate(_ app: NSApplication) -> NSApplication.TerminateReply {
        model.shouldQuit()
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ app: NSApplication) -> Bool { false }
}
