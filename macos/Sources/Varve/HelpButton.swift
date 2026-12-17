import SwiftUI

/// The question mark after a label or title that holds its explanation. Explanations never go as
/// a line under a field or title: they go here. A focusable button (keyboard, VoiceOver) that
/// shows the text in a popover when clicked and as a tooltip on hover.
struct HelpButton: View {
    let text: String
    @State private var shown = false

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        Button {
            shown.toggle()
        } label: {
            Image(systemName: "questionmark.circle")
                .foregroundStyle(.secondary)
        }
        .buttonStyle(.borderless)
        .help(text)
        .accessibilityLabel("Help")
        .accessibilityHint(text)
        .popover(isPresented: $shown, arrowEdge: .trailing) {
            Text(text)
                .fixedSize(horizontal: false, vertical: true)
                .frame(width: 280, alignment: .leading)
                .padding()
        }
    }
}

/// A label with its question mark, for `LabeledContent`, `TextField` and `Toggle` labels.
struct HelpLabel: View {
    let title: String
    let help: String?

    init(_ title: String, help: String?) {
        self.title = title
        self.help = help
    }

    var body: some View {
        HStack(spacing: 4) {
            Text(title)
            if let help, !help.isEmpty {
                HelpButton(help)
            }
        }
    }
}

/// The title at the top of a sheet. A sheet shows no window title, so `navigationTitle` alone
/// leaves it unnamed.
struct SheetTitle: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(title)
            .font(.headline)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .accessibilityAddTraits(.isHeader)
    }
}

/// A form row with a bordered field: its label, the label's question mark, and its validation
/// error under it. The connection editor and the app's sheets draw their fields with it.
struct FormField<Content: View>: View {
    let label: String
    let help: String?
    let issue: String?
    @ViewBuilder let content: Content

    init(_ label: String, help: String? = nil, issue: String? = nil, @ViewBuilder content: () -> Content) {
        self.label = label
        self.help = help
        self.issue = issue
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            LabeledContent {
                content
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
            } label: {
                HelpLabel(label, help: help)
            }
            if let issue {
                FieldIssue(issue)
            }
        }
    }
}

/// A validation error under its field.
struct FieldIssue: View {
    let message: String

    init(_ message: String) {
        self.message = message
    }

    var body: some View {
        Text(message)
            .font(.callout)
            .foregroundStyle(.red)
            .frame(maxWidth: .infinity, alignment: .trailing)
            .accessibilityLabel("Error: \(message)")
    }
}
