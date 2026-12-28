import AppKit
import Observation
import ServoKit
import ServoProtocol
import SwiftUI

/// What one window shows, and what it showed before.
@Observable final class Place {
    enum Spot: Equatable {
        /// A session that has not begun, in the project at this root.
        case new(root: String)
        case session(Servo.SessionId)
    }

    @ObservationIgnored let desk: Desk
    @ObservationIgnored let focus = FieldFocus()
    private(set) var conversation: Conversation?
    private(set) var reading = Reading()
    /// Turns when the card should get the keyboard.
    private(set) var cardCalls = 0
    private var past: [Spot] = []
    private var at = -1

    init(_ desk: Desk) { self.desk = desk }

    var spot: Spot? {
        guard let conversation else { return nil }
        return conversation.session.map(Spot.session) ?? .new(root: conversation.root)
    }

    func open(_ id: Servo.SessionId) { go(to: .session(id)) }
    func new(in root: String) { go(to: .new(root: root)) }

    /// A new session in the workspace that is in view, or else in the one used last.
    func newHere() {
        if let root = conversation?.root ?? desk.groups.first?.id {
            new(in: root)
        } else {
            chooseFolder()
        }
    }

    private func go(to spot: Spot) {
        settle()
        guard spot != self.spot, let next = find(spot) else { return focus.take() }
        past.removeSubrange((at + 1)...)
        past.append(spot)
        at = past.count - 1
        show(next)
    }

    /// The session that was new when it was shown has an ID by now.
    private func settle() {
        guard past.indices.contains(at), let spot else { return }
        past[at] = spot
    }

    private func find(_ spot: Spot) -> Conversation? {
        switch spot {
        case .new(let root): desk.newConversation(in: root)
        case .session(let id): desk.conversation(id)
        }
    }

    private func show(_ next: Conversation) {
        guard next !== conversation else { return }
        let old = conversation
        reading = Reading()
        conversation = next
        desk.shows(next)
        if let old { desk.leaves(old) }
    }

    /// The window is closed. It stops nothing.
    func close() {
        if let conversation { desk.leaves(conversation) }
        conversation = nil
    }

    // MARK: Back and forward

    private func step(_ by: Int) -> Int? {
        var next = at + by
        while past.indices.contains(next) {
            // One that was deleted is passed over.
            if past[next] != spot, find(past[next]) != nil { return next }
            next += by
        }
        return nil
    }

    var canGoBack: Bool {
        _ = conversation
        return step(-1) != nil
    }
    var canGoForward: Bool {
        _ = conversation
        return step(1) != nil
    }

    func goBack() { move(-1) }
    func goForward() { move(1) }

    private func move(_ by: Int) {
        settle()
        guard let next = step(by), let found = find(past[next]) else { return }
        at = next
        show(found)
    }

    // MARK: Commands

    func goToCard() { cardCalls += 1 }

    /// Start in a folder that the owner picks.
    func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Open"
        panel.message = "Choose the folder that Servo works in"
        panel.begin { [weak self] answer in
            guard answer == .OK, let folder = panel.url else { return }
            MainActor.assumeIsolated { self?.open(folder: folder) }
        }
    }

    func open(folder: URL) {
        Task {
            do {
                let root = try await desk.add(folder: folder)
                if let conversation, conversation.isNew, !conversation.draft.isEmpty {
                    // What was typed for a new session goes along.
                    conversation.choose(root: root)
                } else {
                    new(in: root)
                }
            } catch let problem as Problem {
                conversation?.notice = problem
            }
        }
    }
}
