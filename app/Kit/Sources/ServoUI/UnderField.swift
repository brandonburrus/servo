import ServoKit
import ServoProtocol
import SwiftUI

/// Model, effort, and mode at the left, and what it costs at the right.
struct UnderField: View {
    let conversation: Conversation
    let desk: Desk
    let place: Place
    let offers: Servo.ModelOffers?
    let load: () async -> Void
    /// The menu that is open.
    @State private var open: Kind?
    /// Where the button of each menu begins.
    @State private var starts: [Kind: CGFloat] = [:]
    @State private var width: CGFloat = 0

    private enum Kind: String {
        case model = "Model"
        case effort = "Effort"
        case mode = "Permission mode"
        case workspace = "Workspace"

        var width: CGFloat {
            switch self {
            case .model: 260
            case .effort: 200
            case .mode: 330
            case .workspace: 250
            }
        }
    }

    var body: some View {
        HStack(spacing: 14) {
            models
            if !efforts.isEmpty {
                button(.effort) { label(chosenEffort?.capitalized ?? "Effort") }
            }
            button(.mode) { label(mode?.name ?? "Mode") }
            Spacer(minLength: 8)
            if conversation.isNew {
                button(.workspace) { label(desk.name(ofWorkspace: conversation.root)) }
            } else {
                if let cost = conversation.spending?.cost {
                    Text(Words.cost(cost)).monospacedDigit().help("What this session cost")
                }
                if let use = conversation.context, let used = use.used, let window = use.window,
                    window > 0
                {
                    let part = Double(used) / Double(window)
                    HStack(spacing: 6) {
                        Ring(part: part)
                        Text("\(Ring.percent(part))%").monospacedDigit()
                            .foregroundStyle(Color.ink).accessibilityHidden(true)
                    }
                    .help("The context is \(Ring.percent(part))% full")
                }
            }
        }
        .font(.servo(13)).foregroundStyle(Color.dim)
        // It begins where the text of the field does.
        .padding(.leading, 18).padding(.trailing, 16).frame(height: 28)
        .lineLimit(1)
        .coordinateSpace(.named("under"))
        .onGeometryChange(for: CGFloat.self) {
            $0.size.width
        } action: {
            width = $0
        }
        .overlay(alignment: .bottomLeading) {
            if let open {
                let wide = min(open.width, width)
                DropMenu(
                    name: open.rawValue, choices: choices(of: open), corner: .bottomLeading
                ) {
                    self.open = nil
                }
                .frame(width: wide)
                // Its icons are over the beginning of the button, as far as the window lets it.
                .offset(x: min(max((starts[open] ?? 0) - 15, 0), width - wide), y: -30)
                .id(open)
            }
        }
    }

    /// What opens a menu.
    private func button(_ kind: Kind, @ViewBuilder label: () -> some View) -> some View {
        Button {
            open = open == kind ? nil : kind
        } label: {
            label()
        }
        .buttonStyle(MenuButton(isOpen: open == kind)).fixedSize()
        .onGeometryChange(for: CGFloat.self) {
            $0.frame(in: .named("under")).minX
        } action: {
            starts[kind] = $0
        }
        .help(kind.rawValue).accessibilityLabel(kind.rawValue)
    }

    private func choices(of kind: Kind) -> [Choice] {
        switch kind {
        case .model: modelChoices
        case .effort: effortChoices
        case .mode: modeChoices
        case .workspace: workspaceChoices
        }
    }

    // MARK: Model

    private var current: String? {
        (conversation.isNew ? conversation.chosen.model : nil) ?? conversation.modelName
            ?? offers?.current
    }

    private func model(_ name: String?) -> (
        provider: Servo.ProviderOffers, model: Servo.OfferedModel
    )? {
        guard let name else { return nil }
        for provider in offers?.providers ?? [] {
            for model in provider.models where "\(provider.name)/\(model.id)" == name {
                return (provider, model)
            }
        }
        return nil
    }

    private var modelChoices: [Choice] {
        (offers?.providers ?? []).flatMap { provider in
            let shown = provider.models.filter { $0.featured && $0.unusable == nil }
            return shown.enumerated().map { index, model in
                let name = "\(provider.name)/\(model.id)"
                return Choice(
                    id: name, name: model.displayName ?? model.id, icon: .logo(provider.name),
                    head: index == 0 ? provider.displayName ?? provider.name : nil,
                    isOn: name == current
                ) {
                    guard name != current else { return }
                    conversation.set(model: name, effort: nil)
                    Task { await load() }
                }
            }
        }
    }

    private var models: some View {
        button(.model) {
            HStack(spacing: 5) {
                if let provider = current?.split(separator: "/", maxSplits: 1).first {
                    Logo(provider: String(provider))
                }
                label(
                    model(current).map { $0.model.displayName ?? $0.model.id }
                        ?? current?.split(separator: "/", maxSplits: 1).last.map(String.init)
                        ?? "Model")
            }
            .foregroundStyle(Color.ink)
        }
        .onHover { if $0 { Task { await load() } } }
    }

    // MARK: Effort

    private var efforts: [String] {
        if !conversation.isNew, let supported = conversation.model?.reasoning.supported {
            return supported
        }
        return model(current)?.model.efforts ?? []
    }

    private var chosenEffort: String? {
        conversation.isNew
            ? conversation.chosen.effort ?? model(current)?.model.effort
            : conversation.model?.reasoning.effort
    }

    private var effortChoices: [Choice] {
        let all = efforts
        return all.enumerated().map { index, effort in
            Choice(
                id: effort, name: effort.capitalized,
                icon: .bars(Double(index + 1) / Double(all.count)),
                isOn: effort == chosenEffort
            ) {
                if effort != chosenEffort { conversation.set(effort: effort) }
            }
        }
    }

    // MARK: Mode

    private var mode: Servo.PermissionMode? {
        conversation.isNew ? conversation.chosen.mode : conversation.mode
    }

    private var modeChoices: [Choice] {
        [Servo.PermissionMode.all, .auto, .manual].map { mode in
            Choice(
                id: mode.rawValue, name: mode.name, icon: .symbol(UnderField.icon(mode)),
                about: mode.about, isOn: mode == self.mode
            ) {
                if mode != self.mode { conversation.set(mode: mode) }
            }
        }
    }

    private static func icon(_ mode: Servo.PermissionMode) -> String {
        switch mode {
        case .all: "shield.slash"
        case .auto: "checkmark.shield"
        case .manual, .newer: "hand.raised"
        }
    }

    // MARK: Workspace

    private var workspaceChoices: [Choice] {
        desk.groups.filter { !$0.isMissing }.map { group in
            Choice(
                id: group.id, name: group.name, icon: .symbol("folder"),
                isOn: group.id == conversation.root
            ) {
                if group.id != conversation.root { conversation.choose(root: group.id) }
            }
        } + [
            Choice(
                id: "", name: "Choose a folder…", icon: .symbol("folder.badge.plus"),
                isApart: true, pick: place.chooseFolder)
        ]
    }

    // MARK: Parts

    private func label(_ text: String) -> some View {
        HStack(spacing: 4) {
            Text(text)
            Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold))
        }
    }
}

/// The button of a menu. Its ground, under the pointer and while the menu is open, stands out
/// around it, so that nothing moves.
private struct MenuButton: ButtonStyle {
    let isOpen: Bool
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background {
                Capsule().fill(isOpen ? Color.chip : isOver ? Color.over : .clear)
                    .padding(.horizontal, -7).padding(.vertical, -5)
            }
            .contentShape(.rect.inset(by: -5))
            .onHover { isOver = $0 }
            .hand()
    }
}

/// How full the context is.
struct Ring: View {
    let part: Double

    static func percent(_ part: Double) -> Int { Int((min(max(part, 0), 1) * 100).rounded()) }

    var body: some View {
        let part = min(max(part, 0), 1)
        ZStack {
            Circle().stroke(Color.hair, lineWidth: 2.5)
            Circle().trim(from: 0, to: part)
                .stroke(Ring.color(part), style: .init(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: 13, height: 13)
        .accessibilityLabel("Context")
        .accessibilityValue("\(Ring.percent(part))% full")
    }

    /// Green up to 30%, over yellow at 50% and orange at 70%, to red from 90%.
    static func color(_ part: Double) -> Color {
        let stops: [(Double, Color)] = [
            (0.3, .okay), (0.5, .yellow), (0.7, .orange), (0.9, .bad),
        ]
        guard part > stops[0].0 else { return stops[0].1 }
        for (low, high) in zip(stops, stops.dropFirst()) where part < high.0 {
            return low.1.mix(with: high.1, by: (part - low.0) / (high.0 - low.0))
        }
        return stops[stops.count - 1].1
    }
}
