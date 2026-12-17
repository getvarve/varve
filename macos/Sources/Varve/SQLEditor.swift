import AppKit
import SwiftUI
import VarveKit

/// The SQL text of a query editor: a plain text view with a monospaced font, no smart quotes or
/// other substitutions, and the error of the last run underlined.
struct SQLEditor: NSViewRepresentable {
    @Bindable var model: QueryEditorModel

    func makeCoordinator() -> Coordinator {
        Coordinator(model: model)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSTextView.scrollableTextView()
        scrollView.borderType = .noBorder
        scrollView.drawsBackground = false
        guard let textView = scrollView.documentView as? NSTextView else { return scrollView }
        textView.delegate = context.coordinator
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.usesFindBar = true
        textView.isIncrementalSearchingEnabled = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.isContinuousSpellCheckingEnabled = false
        textView.isGrammarCheckingEnabled = false
        textView.isAutomaticLinkDetectionEnabled = false
        textView.smartInsertDeleteEnabled = false
        textView.font = Self.font
        textView.typingAttributes = [.font: Self.font, .foregroundColor: NSColor.textColor]
        textView.textContainerInset = NSSize(width: 8, height: 10)
        textView.drawsBackground = false
        textView.setAccessibilityLabel("SQL")
        textView.string = model.text
        context.coordinator.appliedReplacement = model.replacement?.id
        context.coordinator.applyMark(model.mark, to: textView)
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? NSTextView else { return }
        let coordinator = context.coordinator
        coordinator.model = model
        // A text set from outside goes in as one change the user can undo.
        if let replacement = model.replacement, replacement.id != coordinator.appliedReplacement {
            coordinator.appliedReplacement = replacement.id
            if textView.string != replacement.text {
                let whole = NSRange(location: 0, length: (textView.string as NSString).length)
                if textView.shouldChangeText(in: whole, replacementString: replacement.text) {
                    textView.replaceCharacters(in: whole, with: replacement.text)
                    textView.didChangeText()
                    textView.setSelectedRange(NSRange(location: (replacement.text as NSString).length, length: 0))
                }
            }
        }
        if textView.string != model.text {
            textView.string = model.text
        }
        if coordinator.shownMark != model.mark {
            coordinator.applyMark(model.mark, to: textView)
        }
    }

    static let font = NSFont.monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)

    final class Coordinator: NSObject, NSTextViewDelegate {
        var model: QueryEditorModel
        var appliedReplacement: UUID?
        private(set) var shownMark: ErrorMark?

        init(model: QueryEditorModel) {
            self.model = model
        }

        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            if model.text != textView.string {
                model.text = textView.string
            }
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            let range = textView.selectedRange()
            if model.selection != range {
                model.selection = range
            }
        }

        /// Underlines the error range in red and scrolls it into view; nil removes the mark.
        func applyMark(_ mark: ErrorMark?, to textView: NSTextView) {
            shownMark = mark
            guard let storage = textView.textStorage else { return }
            let whole = NSRange(location: 0, length: storage.length)
            storage.beginEditing()
            storage.removeAttribute(.underlineStyle, range: whole)
            storage.removeAttribute(.underlineColor, range: whole)
            storage.removeAttribute(.backgroundColor, range: whole)
            if let mark, NSMaxRange(mark.range) <= storage.length, mark.range.length > 0 {
                storage.addAttributes([
                    .underlineStyle: NSUnderlineStyle.thick.rawValue,
                    .underlineColor: NSColor.systemRed,
                    .backgroundColor: NSColor.systemRed.withAlphaComponent(0.15),
                ], range: mark.range)
            }
            storage.endEditing()
            if let mark, NSMaxRange(mark.range) <= storage.length {
                textView.scrollRangeToVisible(mark.range)
            }
        }
    }
}
