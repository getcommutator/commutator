//! A masked number field: `"99:99"`, `"9999-99-99 99:99"`. Each run of `9`
//! is a field of that many digits; everything else is drawn between them,
//! so a separator can't be typed over or deleted. A field keeps digits only,
//! capped by its max; filling it, or typing a separator, goes on to the next,
//! and Backspace in an empty one goes back.

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*, px,
};

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::theme::Theme;

pub enum MaskedInputEvent {
    Edited,
}

struct Field {
    input: Entity<ComposerInput>,
    len: usize,
    max: u32,
    /// The text as last seen: growing to `len` is typing on.
    was: String,
}

pub struct MaskedInput {
    fields: Vec<Field>,
    /// The text before each field and after the last (`seps[i]` precedes
    /// field `i`).
    seps: Vec<SharedString>,
    text_size: f32,
    focus_next: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MaskedInputEvent> for MaskedInput {}

impl MaskedInput {
    /// `maxes` caps each field in turn (a missing one: all nines);
    /// `placeholder` is a value in the mask's shape, shown while empty.
    pub fn new(
        mask: &str,
        maxes: &[u32],
        placeholder: &str,
        (text_size, line_height): (f32, f32),
        cx: &mut Context<Self>,
    ) -> Self {
        let (lens, seps) = parse(mask);
        let hints = runs(placeholder);
        let mut subscriptions = Vec::new();
        let fields = lens
            .iter()
            .enumerate()
            .map(|(ix, &len)| {
                let hint = SharedString::from(hints.get(ix).cloned().unwrap_or_default());
                let input = cx.new(|cx| {
                    ComposerInput::new(hint, cx)
                        .with_tab_stop()
                        .with_single_line()
                        .with_text_metrics(text_size, line_height)
                });
                subscriptions.push(cx.subscribe(&input, move |this: &mut Self, _, event, cx| {
                    if let ComposerInputEvent::Edited = event {
                        this.edited(ix, cx);
                    }
                }));
                Field {
                    input,
                    len,
                    max: maxes
                        .get(ix)
                        .copied()
                        .unwrap_or(10u32.saturating_pow(len as u32) - 1),
                    was: String::new(),
                }
            })
            .collect();
        Self {
            fields,
            seps,
            text_size,
            focus_next: None,
            _subscriptions: subscriptions,
        }
    }

    fn edited(&mut self, ix: usize, cx: &mut Context<Self>) {
        let field = &mut self.fields[ix];
        let text = field.input.read(cx).text().to_owned();
        let clean = digits(&text, field.len, field.max);
        if clean != text {
            // A typed separator goes on, as on a clock.
            if !clean.is_empty() && text.chars().any(|c| !c.is_ascii_digit()) {
                self.focus_next = Some(ix + 1);
            }
            // Its own Edited comes back with the clean text.
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_text(clean, cx));
            return;
        }
        if field.was.len() < field.len && clean.len() == field.len {
            self.focus_next = Some(ix + 1);
        }
        field.was = clean;
        cx.emit(MaskedInputEvent::Edited);
        cx.notify();
    }

    /// Each field's digits, as typed (not padded).
    pub fn values(&self, cx: &gpui::App) -> Vec<String> {
        self.fields
            .iter()
            .map(|f| f.input.read(cx).text().to_owned())
            .collect()
    }

    /// Fill the fields from the digit runs of `text`, in order.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let mut values = runs(text).into_iter();
        for field in &mut self.fields {
            let value = digits(&values.next().unwrap_or_default(), field.len, field.max);
            // Seen already, so it doesn't count as typing on.
            field.was = value.clone();
            field
                .input
                .update(cx, |input, cx| input.set_text(value, cx));
        }
    }
}

impl Focusable for MaskedInput {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.fields[0].input.read(cx).focus_handle(cx)
    }
}

impl Render for MaskedInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(field) = self.focus_next.take().and_then(|ix| self.fields.get(ix)) {
            window.focus(&field.input.read(cx).focus_handle(cx), cx);
        }
        let muted = Theme::of(cx).text_muted;
        // A digit's advance in most UI faces, a little over half the size.
        let digit = self.text_size * 0.62;
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .text_size(px(self.text_size))
            // Caught before the field's own Backspace, which stops the key there
            // even when it has nothing to delete.
            .capture_action(
                cx.listener(|this, _: &crate::composer::Backspace, window, cx| {
                    let focused = this
                        .fields
                        .iter()
                        .position(|f| f.input.read(cx).focus_handle(cx).is_focused(window));
                    if let Some(ix) = focused.filter(|ix| *ix > 0)
                        && this.fields[ix].input.read(cx).text().is_empty()
                    {
                        let previous = this.fields[ix - 1].input.read(cx).focus_handle(cx);
                        window.focus(&previous, cx);
                        cx.stop_propagation();
                    }
                }),
            );
        for (ix, field) in self.fields.iter().enumerate() {
            let sep = &self.seps[ix];
            if !sep.is_empty() {
                row = row.child(div().px(px(1.0)).text_color(muted).child(sep.clone()));
            }
            row = row.child(
                div()
                    .w(px(field.len as f32 * digit + 4.0))
                    .child(field.input.clone()),
            );
        }
        let tail = self.seps.last().filter(|s| !s.is_empty()).cloned();
        row.children(tail.map(|s| div().px(px(1.0)).text_color(muted).child(s)))
    }
}

/// The mask's field lengths, and the text before each field and after the
/// last.
fn parse(mask: &str) -> (Vec<usize>, Vec<SharedString>) {
    let mut lens = Vec::new();
    let mut seps = Vec::new();
    let mut sep = String::new();
    let mut len = 0;
    for c in mask.chars() {
        if c == '9' {
            len += 1;
            continue;
        }
        if len > 0 {
            lens.push(len);
            seps.push(SharedString::from(std::mem::take(&mut sep)));
            len = 0;
        }
        sep.push(c);
    }
    if len > 0 {
        lens.push(len);
        seps.push(SharedString::from(std::mem::take(&mut sep)));
    }
    seps.push(SharedString::from(sep));
    (lens, seps)
}

/// The runs of digits in `text`.
fn runs(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A field's text kept to digits: `len` of them at most, and `max`.
fn digits(text: &str, len: usize, max: u32) -> String {
    let kept: String = text
        .chars()
        .filter(char::is_ascii_digit)
        .take(len)
        .collect();
    match kept.parse::<u32>() {
        Ok(n) if n > max => max.to_string(),
        _ => kept,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_split_into_fields_and_separators() {
        let (lens, seps) = parse("9999-99-99 99:99");
        assert_eq!(lens, [4, 2, 2, 2, 2]);
        assert_eq!(seps, ["", "-", "-", " ", ":", ""]);
        let (lens, seps) = parse("99 min");
        assert_eq!(lens, [2]);
        assert_eq!(seps, ["", " min"]);
    }

    #[test]
    fn fields_keep_digits() {
        assert_eq!(digits("12:3", 2, 23), "12");
        assert_eq!(digits("фыв9", 2, 23), "9");
        assert_eq!(digits("99", 2, 23), "23");
        assert_eq!(digits("", 2, 59), "");
        assert_eq!(runs("2026-12-24 09:00"), ["2026", "12", "24", "09", "00"]);
    }
}
