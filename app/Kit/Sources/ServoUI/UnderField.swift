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

    var body: some View {
        HStack(spacing: 14) {
            models
            if !efforts.isEmpty { effort }
            modes
            Spacer(minLength: 8)
            if conversation.isNew {
                workspaces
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
        .font(.system(size: 13)).foregroundStyle(Color.dim)
        // It begins where the text of the field does.
        .padding(.leading, 18).padding(.trailing, 16).frame(height: 28)
        .lineLimit(1)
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

    private var models: some View {
        Menu {
            ForEach(offers?.providers ?? [], id: \.name) { provider in
                let shown = provider.models.filter { $0.featured && $0.unusable == nil }
                if !shown.isEmpty {
                    Section(provider.displayName ?? provider.name) {
                        ForEach(shown, id: \.id) { model in
                            let name = "\(provider.name)/\(model.id)"
                            Toggle(
                                model.displayName ?? model.id, systemImage: "sparkle",
                                isOn: chosen(name == current) {
                                    conversation.set(model: name, effort: nil)
                                    Task { await load() }
                                })
                        }
                    }
                }
            }
        } label: {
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
        .modifier(Plain(name: "Model"))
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

    private var effort: some View {
        Menu {
            ForEach(efforts, id: \.self) { effort in
                Toggle(
                    effort.capitalized, systemImage: "gauge.with.dots.needle.50percent",
                    isOn: chosen(effort == chosenEffort) { conversation.set(effort: effort) })
            }
        } label: {
            label(chosenEffort?.capitalized ?? "Effort")
        }
        .modifier(Plain(name: "Effort"))
    }

    // MARK: Mode

    private var mode: Servo.PermissionMode? {
        conversation.isNew ? conversation.chosen.mode : conversation.mode
    }

    private var modes: some View {
        Menu {
            ForEach([Servo.PermissionMode.all, .auto, .manual], id: \.rawValue) { mode in
                Toggle(isOn: chosen(mode == self.mode) { conversation.set(mode: mode) }) {
                    Label(mode.name, systemImage: UnderField.icon(mode))
                    Text(mode.about)
                }
            }
        } label: {
            label(mode?.name ?? "Mode")
        }
        .modifier(Plain(name: "Permission mode"))
    }

    private static func icon(_ mode: Servo.PermissionMode) -> String {
        switch mode {
        case .all: "bolt"
        case .auto: "checkmark.shield"
        case .manual, .newer: "hand.raised"
        }
    }

    // MARK: Workspace

    private var workspaces: some View {
        Menu {
            ForEach(desk.groups.filter { !$0.isMissing }) { group in
                Toggle(
                    group.name, systemImage: "folder",
                    isOn: chosen(group.id == conversation.root) {
                        conversation.choose(root: group.id)
                    })
            }
            Divider()
            Button("Choose a folder…", systemImage: "folder.badge.plus") { place.chooseFolder() }
        } label: {
            label(desk.name(ofWorkspace: conversation.root))
        }
        .modifier(Plain(name: "Workspace"))
    }

    // MARK: Parts

    private func label(_ text: String) -> some View {
        HStack(spacing: 4) {
            Text(text)
            Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold))
        }
    }

    /// A mark in a menu that can only be put on.
    private func chosen(_ isOn: Bool, _ choose: @escaping () -> Void) -> Binding<Bool> {
        Binding {
            isOn
        } set: { _ in
            if !isOn { choose() }
        }
    }

    private struct Plain: ViewModifier {
        let name: String

        func body(content: Content) -> some View {
            content.menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .help(name).accessibilityLabel(name)
        }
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
