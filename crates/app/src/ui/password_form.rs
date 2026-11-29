//! "Create a master password": password, confirm, show/hide and the strength meter.
//! Used at first run, after a recovery-key unlock and in Settings (decision 007).

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Window, div,
    prelude::*, relative,
};

use super::theme::px;
use shellf_core::SecretString;
use shellf_vault::StrengthReport;
use shellf_vault::strength::evaluate;

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, checkbox, error_text};
use crate::logic::format::strength_fraction;

/// The requirement shown under the meter (decision 007).
pub const REQUIREMENT: &str = "At least 12 characters, rated Good or better";

/// The form asks its owner to go on: the password is acceptable and both fields match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasswordSubmitted;

pub struct PasswordForm {
    password: Entity<TextField>,
    confirm: Entity<TextField>,
    show: bool,
    report: Option<StrengthReport>,
    submit_label: SharedString,
    /// Set by the owner, for example during the wrong-password wait: no submitting.
    blocked: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PasswordSubmitted> for PasswordForm {}

impl PasswordForm {
    /// `first_tab` is the tab index of the first field; the form uses two.
    pub fn new(
        cx: &mut Context<Self>,
        submit_label: impl Into<SharedString>,
        first_tab: isize,
    ) -> Self {
        let password = cx.new(|cx| TextField::new(cx, "New master password", true, first_tab));
        let confirm = cx.new(|cx| TextField::new(cx, "Type it again", true, first_tab + 1));
        let subscriptions = vec![
            cx.subscribe(
                &password,
                |this, _, event: &TextFieldEvent, cx| match event {
                    TextFieldEvent::Changed => this.password_changed(cx),
                    TextFieldEvent::Submitted => this.try_submit(cx),
                },
            ),
            cx.subscribe(
                &confirm,
                |this, _, event: &TextFieldEvent, cx| match event {
                    TextFieldEvent::Changed => cx.notify(),
                    TextFieldEvent::Submitted => this.try_submit(cx),
                },
            ),
        ];
        Self {
            password,
            confirm,
            show: false,
            report: None,
            submit_label: submit_label.into(),
            blocked: false,
            _subscriptions: subscriptions,
        }
    }

    fn password_changed(&mut self, cx: &mut Context<Self>) {
        let field = self.password.read(cx);
        self.report = (!field.is_empty()).then(|| evaluate(field.text()));
        cx.notify();
    }

    fn matches(&self, cx: &Context<Self>) -> bool {
        self.password.read(cx).text() == self.confirm.read(cx).text()
    }

    /// True when the password meets the policy and both fields match.
    pub fn is_ready(&self, cx: &Context<Self>) -> bool {
        !self.blocked && self.report.as_ref().is_some_and(|r| r.acceptable) && self.matches(cx)
    }

    fn try_submit(&mut self, cx: &mut Context<Self>) {
        if self.is_ready(cx) {
            cx.emit(PasswordSubmitted);
        }
    }

    /// The new password if the form is ready (then both fields are cleared), else `None`.
    pub fn take_password(&mut self, cx: &mut Context<Self>) -> Option<SecretString> {
        if !self.is_ready(cx) {
            return None;
        }
        let secret = self.password.update(cx, |f, cx| f.take_secret(cx));
        self.confirm.update(cx, |f, cx| f.clear(cx));
        self.report = None;
        cx.notify();
        Some(secret)
    }

    /// Blocks or allows submitting (the Continue button is disabled while blocked).
    pub fn set_blocked(&mut self, blocked: bool, cx: &mut Context<Self>) {
        if self.blocked != blocked {
            self.blocked = blocked;
            cx.notify();
        }
    }

    /// Wipes both fields.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.password.update(cx, |f, cx| f.clear(cx));
        self.confirm.update(cx, |f, cx| f.clear(cx));
        self.report = None;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        self.password.read(cx).focus(window);
    }

    fn toggle_show(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.show = !self.show;
        let masked = !self.show;
        self.password.update(cx, |f, cx| f.set_masked(masked, cx));
        self.confirm.update(cx, |f, cx| f.set_masked(masked, cx));
        cx.notify();
    }

    fn render_meter(&self) -> impl IntoElement {
        let (fraction, colour) = match &self.report {
            Some(r) => (strength_fraction(r.score), theme::strength(r.score)),
            None => (0.0, theme::border()),
        };
        let mut details = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(theme::text::MD));
        if let Some(report) = &self.report {
            details = details.child(
                div()
                    .text_color(colour)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Strength: {}", report.label)),
            );
            if let Some(problem) = &report.problem {
                details = details.child(
                    div()
                        .text_color(theme::text_muted())
                        .child(SharedString::from(problem.clone())),
                );
            }
            if let Some(tip) = report.suggestions.first() {
                details = details.child(
                    div()
                        .text_color(theme::text_muted())
                        .child(SharedString::from(format!("Tip: {tip}"))),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .w_full()
                    .h(px(6.))
                    .rounded(px(theme::radius::SM))
                    .bg(theme::border())
                    .child(
                        div()
                            .h_full()
                            .w(relative(fraction))
                            .rounded(px(theme::radius::SM))
                            .bg(colour),
                    ),
            )
            .child(details)
            .child(
                div()
                    .text_size(px(theme::text::MD))
                    .text_color(theme::text_muted())
                    .child(REQUIREMENT),
            )
    }
}

impl Render for PasswordForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.is_ready(cx);
        let mismatch = !self.confirm.read(cx).is_empty() && !self.matches(cx);
        let label = |text: &'static str| {
            div()
                .text_size(px(theme::text::MD))
                .text_color(theme::text_muted())
                .child(text)
        };
        let submit = cx.listener(|this, _: &ClickEvent, _, cx| this.try_submit(cx));
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .w_full()
            .child(label("Master password"))
            .child(self.password.clone())
            .child(self.render_meter())
            .child(div().h(px(4.)))
            .child(label("Type it again"))
            .child(self.confirm.clone())
            .when(mismatch, |d| {
                d.child(error_text("The two passwords do not match."))
            })
            .child(checkbox(
                "show-password",
                self.show,
                "Show password",
                cx.listener(Self::toggle_show),
            ))
            .child(div().flex().justify_end().child(button(
                "password-submit",
                self.submit_label.clone(),
                ButtonKind::Primary,
                ready,
                submit,
            )))
    }
}
