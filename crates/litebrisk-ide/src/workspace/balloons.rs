//! Which balloon stands in the bottom right corner: one at a time, the answer to what the user
//! just did before anything the IDE says by itself. Once the user has answered something it said
//! by itself, the IDE is quiet for a while instead of coming up with the next thing.

use super::install_offer_ui::Then;
use super::{fade_in, Enter, Workspace};
use gpui::{AnyElement, App, Context};
use std::time::{Duration, Instant};

/// How long nothing comes up by itself after the last thing that did is answered.
const REST: Duration = Duration::from_secs(5 * 60);

/// In the order of their importance.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Balloon {
    /// The project is not trusted: nothing of it runs before the answer.
    Trust,
    /// Help with the run that just failed.
    RunHelp,
    /// A package that what was just started needs.
    Install,
    /// The requirements of the environment that was just made.
    Requirements,
    /// Changes to several files were made: Undo.
    Changes,
    /// The download or the restart of an update.
    Updating,
    Startup,
    // By itself, from here on.
    Setup,
    Ty,
    TypeScript,
    Biome,
    Update,
    Support,
    Shortcut,
}

impl Balloon {
    const ALL: [Balloon; 14] = [
        Balloon::Trust,
        Balloon::RunHelp,
        Balloon::Install,
        Balloon::Requirements,
        Balloon::Changes,
        Balloon::Updating,
        Balloon::Startup,
        Balloon::Setup,
        Balloon::Ty,
        Balloon::TypeScript,
        Balloon::Biome,
        Balloon::Update,
        Balloon::Support,
        Balloon::Shortcut,
    ];

    fn by_itself(self) -> bool {
        self as u8 >= Balloon::Setup as u8
    }
}

#[derive(Default)]
pub(super) struct Balloons {
    /// The one that came by itself and is still there.
    shown: Option<Balloon>,
    /// Nothing comes by itself before this.
    rest: Option<Instant>,
}

/// The balloon to show, of those `wanted`.
fn choose(wanted: &[Balloon], shown: Option<Balloon>, resting: bool) -> Option<Balloon> {
    let first = wanted.iter().copied().find(|b| !b.by_itself());
    // One that is being read is not swapped for another.
    first.or_else(|| shown.filter(|b| wanted.contains(b))).or_else(|| wanted.first().copied().filter(|_| !resting))
}

impl Workspace {
    fn wants_balloon(&self, b: Balloon, cx: &App) -> bool {
        let trusted = !platform::trust::restricted();
        let ty = self.install_offer.as_ref().map(|o| matches!(o.then, Then::Ty));
        // These stand where the short notifications do.
        let free = self.toast.is_none();
        match b {
            Balloon::Trust => self.trust_balloon && !trusted,
            Balloon::RunHelp => self.run_help_offered(),
            Balloon::Install => ty == Some(false),
            Balloon::Requirements => trusted && self.env.read(cx).offer.is_some(),
            Balloon::Changes => self.changes.offers_undo(),
            Balloon::Updating => self.update.balloon && self.update.busy(),
            Balloon::Startup => free && self.startup.busy(),
            Balloon::Setup => trusted && self.setup_offered(),
            // Setting the project up makes the environment ty goes into.
            Balloon::Ty => ty == Some(true) && !self.setup_pending(),
            Balloon::TypeScript => self.lsp.ts.offer,
            Balloon::Biome => self.lsp.biome.offer,
            Balloon::Update => self.update.balloon && !self.update.busy(),
            Balloon::Support => free && self.support_balloon,
            Balloon::Shortcut => free && self.shortcut_balloon().is_some(),
        }
    }

    /// A balloon is up, or waits for its turn.
    pub(super) fn balloon_wanted(&self, cx: &App) -> bool {
        Balloon::ALL.iter().any(|b| *b != Balloon::Shortcut && self.wants_balloon(*b, cx))
    }

    /// The startup tasks' line cannot show yet.
    pub(super) fn startup_waits(&self, cx: &App) -> bool {
        self.toast.is_some() || Balloon::ALL.iter().take_while(|b| **b != Balloon::Startup).any(|b| self.wants_balloon(*b, cx))
    }

    /// `help_lift`: how far above its usual place the help with a failed run stands.
    pub(super) fn render_balloon(&mut self, help_lift: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let wanted: Vec<Balloon> = Balloon::ALL.into_iter().filter(|b| self.wants_balloon(*b, cx)).collect();
        let now = Instant::now();
        // The hint about a shortcut goes by itself, so nobody has answered it.
        if self.balloons.shown.is_some_and(|b| !wanted.contains(&b)) && self.balloons.shown.take() != Some(Balloon::Shortcut) {
            self.balloons.rest = Some(now + REST);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REST).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let resting = self.balloons.rest.is_some_and(|t| now < t);
        let b = choose(&wanted, self.balloons.shown, resting)?;
        if b.by_itself() {
            self.balloons.shown = Some(b);
        }
        let (id, e) = match b {
            Balloon::Trust => ("trust-balloon-in", self.render_trust_balloon(cx)),
            Balloon::RunHelp => ("run-help-in", self.render_run_help(help_lift, cx)),
            Balloon::Install | Balloon::Ty => ("install-offer-in", self.render_install_offer(cx)),
            Balloon::Requirements => ("venv-offer-in", self.render_venv_offer(cx)),
            Balloon::Changes => ("changes-balloon-in", self.render_changes_balloon(cx)),
            Balloon::Updating | Balloon::Update => ("update-balloon-in", self.render_update_balloon(cx)),
            Balloon::Startup => ("startup-in", self.render_startup(cx)),
            Balloon::Setup => ("setup-offer-in", self.render_setup_offer(cx)),
            Balloon::TypeScript => ("ts-offer-in", self.render_ts_offer(cx)),
            Balloon::Biome => ("biome-offer-in", self.render_biome_offer(cx)),
            Balloon::Support => ("support-balloon-in", self.render_support_balloon(cx)),
            Balloon::Shortcut => ("shortcut-balloon-in", self.render_shortcut_balloon(cx)),
        };
        e.map(|e| fade_in(id, e, Enter::Toast))
    }
}

#[cfg(test)]
mod tests {
    use super::{choose, Balloon as B};

    #[test]
    fn one_balloon_and_the_users_own_first() {
        assert_eq!(choose(&[], None, false), None);
        assert_eq!(choose(&[B::Setup, B::Ty, B::Update], None, false), Some(B::Setup));
        assert_eq!(choose(&[B::Install, B::Setup], Some(B::Setup), false), Some(B::Install), "what the user started");
        assert_eq!(choose(&[B::Setup, B::Biome], Some(B::Biome), false), Some(B::Biome), "the one being read stays");
    }

    #[test]
    fn after_an_answer_only_the_users_own_come() {
        assert_eq!(choose(&[B::Ty, B::Update], None, true), None);
        assert_eq!(choose(&[B::RunHelp, B::Ty], None, true), Some(B::RunHelp));
        assert_eq!(choose(&[B::Ty], Some(B::Ty), true), Some(B::Ty));
    }

    #[test]
    fn the_list_is_in_the_order_of_the_names() {
        assert!(B::ALL.windows(2).all(|w| (w[0] as u8) < w[1] as u8));
        assert!(!B::Startup.by_itself() && B::Setup.by_itself());
    }
}
