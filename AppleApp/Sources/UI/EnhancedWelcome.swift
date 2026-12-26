import SwiftUI

/// The color of what this version added.
private enum EnhancedTint {
    static let colors = [Color(red: 0.98, green: 0.27, blue: 0.42), Color(red: 0.62, green: 0.3, blue: 0.96)]
    static var gradient: LinearGradient { LinearGradient(colors: colors, startPoint: .topLeading, endPoint: .bottomTrailing) }
}

/// The mark of BitChord Enhanced, on its way into the Customize page.
struct EnhancedIcon: View {
    var side: CGFloat = 40

    var body: some View {
        Image(systemName: "wand.and.stars")
            .font(.system(size: side * 0.5, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: side, height: side)
            .background(EnhancedTint.gradient, in: .rect(cornerRadius: side * 0.26, style: .continuous))
            .accessibilityHidden(true)
    }
}

/// Customize, as it stands in Settings and in the welcome.
struct CustomizeEntry: View {
    var body: some View {
        HStack(spacing: 14) {
            EnhancedIcon()
            VStack(alignment: .leading, spacing: 2) {
                Text("Customize").font(.headline)
                HStack(spacing: 6) {
                    Text(verbatim: "BitChord Enhanced")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(EnhancedTint.gradient)
                    Text("Buttons, menu, behavior")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}

/// A trace of the same color behind the entry in Settings.
struct EnhancedBackdrop: View {
    var body: some View {
        ZStack {
            #if os(iOS)
            Color(uiColor: .secondarySystemGroupedBackground)
            #endif
            LinearGradient(
                colors: EnhancedTint.colors.map { $0.opacity(0.16) }, startPoint: .topLeading, endPoint: .bottomTrailing
            )
        }
    }
}

/// What BitChord Enhanced is, said once after the setup.
struct EnhancedWelcomeSheet: View {
    static let seenKey = "enhanced_welcome_seen"

    /// Called before it closes when the listener goes on to Customize.
    let customize: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        #if os(macOS)
        VStack(spacing: 24) {
            pitch
            HStack {
                Spacer()
                start.buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
            }
            .controlSize(.large)
        }
        .padding(28)
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
        #else
        ScrollView {
            pitch
                .frame(maxWidth: 420)
                .padding(.horizontal, 32)
                .padding(.top, 44)
                .padding(.bottom, 24)
                .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            start
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .controlSize(.large)
                .frame(maxWidth: 420)
                .padding(.horizontal, 28)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity)
                .background(.bar)
        }
        .presentationDetents([.fraction(0.85), .large])
        .presentationDragIndicator(.visible)
        #endif
    }

    private var start: some View {
        Button { dismiss() } label: {
            Text("Start Listening")
                #if os(iOS)
                .fontWeight(.semibold)
                .frame(maxWidth: .infinity)
                #endif
        }
    }

    private var pitch: some View {
        VStack(spacing: 28) {
            VStack(spacing: 14) {
                EnhancedIcon(side: 64)
                Text("Welcome to BitChord Enhanced")
                    .font(.title.bold())
                    .multilineTextAlignment(.center)
                    .accessibilityAddTraits(.isHeader)
            }
            VStack(alignment: .leading, spacing: 20) {
                point("sparkles", "Why It Exists", "BitChord does a lot, but its screens were ugly and too crowded. This version starts clean, with the music in front.")
                point("tray.full", "Nothing Is Missing", "Every feature of the original is still here. You choose what is on the player, what is in the menu and what is off.")
                point("quote.bubble", "Made for Lyrics", "Words light as they are sung, and follow you to the Dynamic Island.")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                customize()
                dismiss()
            } label: {
                HStack {
                    CustomizeEntry()
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.forward")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(.tertiary)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background { EnhancedBackdrop() }
                .clipShape(.rect(cornerRadius: 16, style: .continuous))
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
        }
    }

    private func point(_ symbol: String, _ title: LocalizedStringKey, _ detail: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 16) {
            Image(systemName: symbol)
                .scaledFont(size: 22)
                .foregroundStyle(.tint)
                .frame(width: 34)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.headline)
                Text(detail)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// Says what this version is, once: after the setup, and before the offer to
/// download the models.
struct EnhancedWelcome: ViewModifier {
    /// The setup is over and nothing else is being said.
    let ready: Bool
    @Environment(AppModel.self) private var appModel
    @AppStorage(EnhancedWelcomeSheet.seenKey) private var seen = false
    @State private var presented = false
    /// The listener went on to the Customize page.
    @State private var customizes = false

    func body(content: Content) -> some View {
        content
            .task(id: ready) {
                guard ready, !seen else { return }
                do { try await Task.sleep(for: .seconds(1.1)) } catch { return }
                presented = true
            }
            .sheet(isPresented: $presented, onDismiss: closed) {
                EnhancedWelcomeSheet { customizes = true }
            }
    }

    private func closed() {
        seen = true
        if customizes {
            customizes = false
            guard let page = URL(string: "bitchord://settings/customize"), SettingsDeepLink.handle(page) else { return }
            #if os(iOS)
            appModel.settingsPresented = true
            #endif
        } else {
            Task {
                // Once this one is off the screen.
                try? await Task.sleep(for: .seconds(0.6))
                appModel.offerAutomixModelsIfNeeded()
            }
        }
    }
}
