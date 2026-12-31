//! How a server works: the line below its terminal, and a window with everything.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

#[path = "../../rmote-core/tests/server/mod.rs"]
mod server;
mod window;

use std::time::Duration;

use gpui_kit::{Entity, TestAppContext, WindowVisibility, test::TestWindowExt as _};
use rmote::{
    settings::{self, Kind, Part},
    statistics::{Page, Sight, Statistics},
    statistics_window::StatisticsWindow,
};
use window::{Before, Fixture, prepare};

/// Every look is two seconds later. The processor has more and more to do.
fn beat(count: usize, line: &str) -> Option<String> {
    let up = 100 + count * 2;
    let (busy, idle) = (count * 100, count * 100);
    let mut said = format!(
        "@up\n{up}.00 1\n@stat\ncpu {busy} 0 0 {idle} 0 0 0 0 0 0\ncpu0 {busy} 0 0 {idle} 0 0 0 0\n\
         procs_running 2\n@load\n0.50 0.40 0.30 2/77 9\n\
         @memory\nMemTotal: 1000000 kB\nMemFree: 20000 kB\nMemAvailable: 50000 kB\n\
         @net\neth0: {} 1 0 0 0 0 0 0 {} 1 0 0 0 0 0 0\n\
         @drives\n8 0 sda {count} 0 {count} 5 1 0 1 1 0 {count} 6\n",
        count * 2000,
        count * 4000
    );
    if line.contains('r') {
        said += "@rooms\nyes\n@disks\n/dev/sda1 100 60 40 60% /\n/dev/sdb1 100 97 3 97% /data\n\
                 @who\nme pts/0 2026-12-31 10:43 . 4711 (10.0.0.5)\n@me\nme\n";
    }
    if line.contains('p') {
        said += &format!(
            "@programs\nyes\n@units\n100\n4096\n@states\n\
             7 (web) S 1 7 7 0 -1 0 0 0 0 0 {} 0 0 0 20 0 3 0 5000 0 25 9\n\
             8 (cron) S 1 7 7 0 -1 0 0 0 0 0 1 0 0 0 20 0 3 0 5000 0 99 9\n\
             @commands\n7 me /usr/bin/web --port 80\n8 root /usr/sbin/cron\n",
            count * 50
        );
    }
    Some(said)
}

fn busy(count: usize, line: &str) -> Option<String> {
    let said = beat(count, line)?;
    let idle = format!("cpu {0} 0 0 {0} 0", count * 100);
    let busy = format!("cpu {} 0 0 9 0", count * 200);
    Some(said.replace(&idle, &busy))
}

async fn with(pulse: Option<server::Pulses>, cx: &mut TestAppContext) -> (Before, Fixture) {
    with_rule(pulse, |_| {}, cx).await
}

async fn with_rule(
    pulse: Option<server::Pulses>,
    more: impl FnOnce(&mut server::Rules),
    cx: &mut TestAppContext,
) -> (Before, Fixture) {
    prepare(cx);
    let before = Before::new();
    before.server.rule(|rules| {
        rules.pulse = pulse;
        rules.scripts = vec![
            (
                "s services;",
                "@services\nId=cron.service\nActiveState=active\nSubState=running\n--\n\
                 Id=web.service\nActiveState=failed\nSubState=failed\n@errors\nit broke\n",
            ),
            ("docker podman", "@none\nyes\n"),
            (
                "s listening;",
                "@listening\ntcp LISTEN 0 1 *:80 *:*\n@connections\nstate 2 ESTAB\npeer 2 10.0.0.5\n",
            ),
            ("s vendor;", "@name\nweb-01\n@vendor\nDell\n@last\nme pts/0\n"),
            ("kill -s TERM 7 ", "\n@ended\ndone\n"),
        ];
        more(rules);
    });
    let host = before.host("web-01", None);
    let window = before.open(cx).await;
    window.befriend();
    cx.update(|cx| settings::change(cx, |choices| choices.greets = false));
    window.resize(1900., 900., cx);
    window.click(("host", host.id), cx);
    window.prompt(cx);
    (before, window)
}

struct Works {
    window: Fixture,
    view: Entity<StatisticsWindow>,
}

impl Fixture {
    fn statistics(&self, cx: &mut TestAppContext) -> Entity<Statistics> {
        self.view
            .read_with(cx, |view, cx| view.statistics(cx))
            .unwrap()
    }

    fn knows<T>(&self, cx: &mut TestAppContext, tell: impl Fn(&Statistics) -> T) -> T {
        self.statistics(cx).read_with(cx, |this, _| tell(this))
    }

    /// The next looks come on the clock of the test.
    fn waits(&self, what: &str, cx: &mut TestAppContext, is_so: impl Fn(&Statistics) -> bool) {
        self.until(what, cx, |cx| {
            cx.executor().advance_clock(Duration::from_millis(300));
            self.in_window(cx, |_, _| {});
            self.knows(cx, &is_so)
        });
    }

    fn works(&self, cx: &mut TestAppContext) -> Works {
        self.until("the window", cx, |cx| {
            self.view
                .read_with(cx, |view, _| !view.statistics_windows().is_empty())
        });
        let there = self
            .view
            .read_with(cx, |view, _| view.statistics_windows()[0]);
        let view = there
            .downcast::<gpui_kit::base::Root>()
            .unwrap()
            .update(cx, |root, _, _| root.view().clone().downcast().unwrap())
            .unwrap();
        Works {
            window: self.beside(there),
            view,
        }
    }
}

fn cpu(this: &Statistics) -> bool {
    this.moment().is_some_and(|moment| moment.cpu.is_some())
}

#[gpui_kit::test]
async fn a_line_below_the_terminal_tells_how_the_server_works(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    for part in ["CPU", "Memory", "Network", "Uptime", "Users", "Disks"] {
        let id = gpui_kit::SharedString::from(format!("bar {part}"));
        assert!(window.sees(id, cx), "{part}");
    }
    window.knows(cx, |this| {
        let moment = this.moment().unwrap();
        assert!((moment.cpu.unwrap().busy() - 50.).abs() < 0.1);
        assert_eq!(moment.traffic(), Some([1000., 2000.]));
        // Memory and the second disk are nearly full.
        let needs: Vec<_> = this.needs().into_iter().map(|need| need.text).collect();
        assert_eq!(needs, ["Disk /data is 97% full", "Memory is 95% full"]);
        // Nobody wants to see the programs now.
        assert!(this.programs().is_none());
    });
    // One tab more on the same server asks no more than one.
    window.keys("ctrl-shift-d", cx);
    window.waits("another look", cx, |this| this.end() > 106.);
    assert_eq!(before.server.pulses()[..2], [1, 1]);
}

#[gpui_kit::test]
async fn nothing_is_asked_when_nobody_looks(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    cx.update(|cx| {
        settings::change(cx, |choices| choices.hidden_parts = vec![Part::Disks]);
    });
    window.in_window(cx, |_, _| {});
    assert!(!window.sees("bar Disks", cx) && window.sees("bar CPU", cx));
    cx.update(|cx| settings::change(cx, |choices| choices.shows_statistics = false));
    window.until("the end", cx, |_| before.server.pulses()[1] == 0);
    assert!(!window.sees("statistics bar", cx));
    // The window has a wish of its own.
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    window.until("the pulse", cx, |_| before.server.pulses()[1] == 1);
    works
        .window
        .in_window(cx, |window, _| window.remove_window());
    drop(works);
    window.until("the end", cx, |_| before.server.pulses()[1] == 0);
    // And so has the start page.
    cx.update(|cx| settings::change(cx, |choices| choices.shows_statistics = true));
    window.until("the pulse", cx, |_| before.server.pulses()[1] == 1);
    window.keys("ctrl-shift-n", cx);
    window.until("the end", cx, |_| before.server.pulses()[1] == 0);
    assert!(!window.sees("statistics bar", cx));
}

#[gpui_kit::test]
async fn the_line_stands_only_below_the_terminal_and_never_jumps(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    let place = |id: &'static str, cx: &mut TestAppContext| {
        window.in_window(cx, |window, _| window.find(id).bounds())
    };
    let (bar, list) = (place("statistics bar", cx), place("sidebar", cx));
    assert!(bar.left() >= list.right(), "not below the list of servers");
    assert!(list.bottom() >= bar.bottom());
    let before = place("bar Network", cx);
    let end = window.knows(cx, Statistics::end);
    window.waits("other figures", cx, |this| this.end() > end);
    assert_eq!(place("bar Network", cx), before);
    // The user puts it in order, and it is seen at once.
    cx.update(|cx| {
        settings::change(cx, |choices| {
            choices.move_part(Part::Network, Part::Processor);
            choices.change_part(Part::Memory, |one| one.kind = Kind::Text);
        });
    });
    window.in_window(cx, |_, _| {});
    assert!(place("bar Network", cx).left() < place("bar CPU", cx).left());
    // In a small window the last ones go, each as a whole.
    window.resize(1100., 900., cx);
    window.let_time_pass(cx);
    assert!(window.sees("bar Network", cx) && !window.sees("bar Users", cx));
    let (last, bar) = (place("bar Network", cx), place("statistics bar", cx));
    assert!(last.right() <= bar.right());
}

#[gpui_kit::test]
async fn the_settings_order_the_line(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    window.click("more statistics", cx);
    window.let_time_pass(cx);
    window.click_label("Customize…", cx);
    window.until_seen("part CPU", cx);
    window.let_time_pass(cx);
    window.click("down CPU", cx);
    window.click("show Memory", cx);
    let parts = |cx: &mut TestAppContext| cx.update(|cx| settings::get(cx).bar_parts());
    let known = parts(cx);
    assert_eq!(known[1].part, Part::Processor);
    assert!(known[0].part == Part::Memory && !known[0].is_shown);
    window.click("reset bar", cx);
    assert_eq!(parts(cx)[0].part, Part::Processor);
    assert!(parts(cx)[1].is_shown);
}

#[gpui_kit::test]
async fn a_server_that_tells_nothing_is_not_asked_again(cx: &mut TestAppContext) {
    let (before, window) = with(None, cx).await;
    window.waits("the answer", cx, |this| this.sight() == Sight::Unknown);
    window.until_seen("bar note", cx);
    assert_eq!(before.server.pulses()[0], 1);
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.until_seen("statistics unknown", cx);
    window.let_time_pass(cx);
    assert_eq!(before.server.pulses()[0], 1);
}

#[gpui_kit::test]
async fn what_was_known_stays_after_a_loss(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    before.server.stay_away(true);
    before.server.hang_up();
    window.until_seen("bar note", cx);
    let end = window.knows(cx, |this| {
        assert!(this.last().is_some() && this.moment().is_some());
        this.end()
    });
    before.server.stay_away(false);
    // It comes back by itself, and goes on.
    window.waits("the figures of later", cx, |this| this.end() > end);
    assert!(window.sees("bar CPU", cx));
}

#[gpui_kit::test]
async fn a_processor_without_rest_is_told(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(busy), cx).await;
    window.waits("the figures", cx, |this| this.end() >= 106.);
    // A short while is nothing.
    assert!(!window.knows(cx, Statistics::is_overloaded));
    window.waits("the warning", cx, Statistics::is_overloaded);
    assert!(window.knows(cx, |this| this.end()) >= 112.);
}

/// Calm for ten looks, then without rest, then calm again.
fn strained(count: usize, line: &str) -> Option<String> {
    let said = beat(count, line)?;
    let hard = count.clamp(10, 25) - 10;
    let (busy, idle) = (count * 10 + hard * 200, count * 20);
    let of_beat = format!("cpu {0} 0 0 {0} 0", count * 100);
    Some(said.replace(&of_beat, &format!("cpu {busy} 0 0 {idle} 0")))
}

#[gpui_kit::test]
async fn the_line_names_who_gives_no_rest(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(strained), cx).await;
    window.waits("the warning", cx, Statistics::is_overloaded);
    window.waits("the name", cx, |this| {
        let needs = this.needs();
        needs
            .iter()
            .any(|need| need.text == "The processor has no rest. web works most")
    });
    // What was then says nothing about later.
    window.waits("the calm", cx, |this| this.programs().is_none());
}

#[gpui_kit::test]
async fn a_double_click_opens_one_window(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    let count = cx.windows().len();
    window.in_window(cx, |window, cx| {
        window.click("bar CPU", cx);
        window.click("bar Memory", cx);
    });
    let works = window.works(cx);
    window.let_time_pass(cx);
    assert_eq!(cx.windows().len(), count + 1);
    works
        .view
        .read_with(cx, |view, _| assert_eq!(view.page(), Page::Memory));
    window.waits("the programs", cx, |this| this.programs().is_some());
    assert_eq!(before.server.pulses()[1], 1);
}

#[gpui_kit::test]
async fn a_server_without_room_is_asked_again(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    // The line has the only one.
    before.server.rule(|rules| rules.most_sessions = 1);
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    window.waits("no answer", cx, |this| this.services.is_late);
    window.knows(cx, |this| assert!(this.services.said.is_none()));
    works
        .window
        .in_window(cx, |window, _| window.remove_window());
    drop(works);
    before.server.rule(|rules| rules.most_sessions = 0);
    for is_shown in [false, true] {
        cx.update(|cx| settings::change(cx, move |choices| choices.shows_statistics = is_shown));
        window.let_time_pass(cx);
    }
    window.waits("the refusal", cx, |this| this.sight() == Sight::Full);
    window.until_seen("bar note", cx);
    before.server.rule(|rules| rules.most_sessions = usize::MAX);
    window.waits("the figures", cx, |this| this.sight() == Sight::Known);
}

#[gpui_kit::test]
async fn a_card_tells_more_under_the_mouse(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    window.in_window(cx, |window, cx| window.hover("bar CPU", cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    window.until_seen("statistics card", cx);
    window.waits("the programs", cx, |this| this.first(1, false).len() == 1);
    window.knows(cx, |this| {
        assert_eq!(this.first(1, true)[0].name, "cron");
    });
    window.click("bar Memory", cx);
    let works = window.works(cx);
    works
        .view
        .read_with(cx, |view, _| assert_eq!(view.page(), Page::Memory));
}

#[gpui_kit::test]
async fn every_server_has_one_window_with_everything(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(beat), cx).await;
    window.click("more statistics", cx);
    window.let_time_pass(cx);
    window.click_label("Open Statistics", cx);
    let works = window.works(cx);
    window.waits("the figures", cx, |this| {
        cpu(this) && this.services.known().is_some() && this.machine.known().is_some()
    });
    works.window.until_seen("needs", cx);
    window.knows(cx, |this| {
        let first = &this.needs()[0];
        assert!(first.is_urgent);
        let needs = this.needs();
        assert!(
            needs
                .iter()
                .any(|need| need.text == "The service web has failed")
        );
    });
    let seen = [
        ("Processor", "graph load"),
        ("Memory", "graph memory"),
        ("Disks", "disk /data"),
        ("Network", "peer 10.0.0.5"),
        ("Services", "service web"),
        ("Containers", "no containers"),
        ("System", "page System"),
        ("Processes", "process 7"),
        ("Overview", "graph cpu"),
    ];
    for (page, id) in seen {
        works.window.click(page, cx);
        works.window.until_seen(id, cx);
    }
    for (list, choice) in [("show last", "1 hour"), ("refresh every", "5 s")] {
        works.window.click(list, cx);
        works.window.let_time_pass(cx);
        works.window.click_label(choice, cx);
        works.window.let_time_pass(cx);
    }
    let paces = cx.update(|cx| {
        let choices = settings::get(cx);
        (choices.window_looks_every, choices.looks_every)
    });
    assert_eq!(
        paces,
        (5, 2),
        "the line below the terminal has a pace of its own"
    );
    works
        .window
        .in_window(cx, |window, cx| window.hover("graph cpu", cx));
    // Once more from the main window: the same one, on the page it shows.
    works.window.click("Disks", cx);
    window.keys("ctrl-shift-y", cx);
    window.view.read_with(cx, |view, _| {
        assert_eq!(view.statistics_windows().len(), 1);
    });
    works
        .view
        .read_with(cx, |view, _| assert_eq!(view.page(), Page::Disks));
}

#[gpui_kit::test]
async fn a_program_is_ended_only_after_a_question(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Processes", cx);
    window.waits("the programs", cx, |this| this.programs().is_some());
    let kills = || {
        let scripts = before.server.scripts();
        scripts.iter().filter(|one| one.contains("kill -s")).count()
    };
    works.window.click("process 7", cx);
    works.window.click("end process", cx);
    works.window.let_time_pass(cx);
    works.window.presses("enter", cx);
    works.window.let_time_pass(cx);
    assert!(!works.window.sees("leave process", cx));
    assert_eq!(kills(), 0);
    works.window.click("end process", cx);
    works.window.let_time_pass(cx);
    works.window.click("term process", cx);
    works.window.until("the order", cx, |_| kills() == 1);
    assert!(
        before
            .server
            .scripts()
            .iter()
            .any(|one| one.contains("= 5000 ]"))
    );
    works.window.let_time_pass(cx);
    // A search leaves only what fits, and mine are without cron.
    works.window.click("only mine", cx);
    works.window.in_window(cx, |_, _| {});
    assert!(works.window.sees("process 7", cx) && !works.window.sees("process 8", cx));
}

#[gpui_kit::test]
async fn a_tab_of_this_computer_has_no_line(cx: &mut TestAppContext) {
    prepare(cx);
    let window = Before::new().open(cx).await;
    window.keys("ctrl-shift-y", cx);
    window.in_window(cx, |_, _| {});
    assert!(!window.sees("statistics bar", cx));
    let windows = window
        .view
        .read_with(cx, |view, _| view.statistics_windows().len());
    assert_eq!(windows, 0);
}

#[gpui_kit::test]
async fn the_program_of_somebody_else_is_ended_as_root(cx: &mut TestAppContext) {
    let rule = |rules: &mut server::Rules| {
        rules.sudo = Some(server::Sudo {
            password: Some("master"),
            ..server::Sudo::default()
        });
        rules.root_scripts = vec![("kill -s KILL 8 ", "\n@ended\ndone\n")];
    };
    let (before, window) = with_rule(Some(beat), rule, cx).await;
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Processes", cx);
    window.waits("the programs", cx, |this| this.programs().is_some());
    works.window.right_click("process 8", cx);
    works.window.click_label("Force End…", cx);
    works.window.until_seen("kill process", cx);
    assert!(!works.window.sees("term process", cx));
    works.window.click("kill process", cx);
    works.window.until_seen("sudo password", cx);
    assert!(before.server.root_scripts().is_empty());
    works.window.fill("sudo password", "master", cx);
    works.window.click("become root", cx);
    works
        .window
        .until("the order", cx, |_| before.server.root_scripts().len() == 1);
    // Nothing of it goes into a command.
    let commands = before.server.commands();
    assert!(!commands.iter().any(|one| one.contains("master")));
}

#[gpui_kit::test]
async fn a_service_is_stopped_by_root_when_it_has_to_be(cx: &mut TestAppContext) {
    let rule = |rules: &mut server::Rules| {
        rules.sudo = Some(server::Sudo::default());
        rules.scripts.push((
            "stop 'cron.service'",
            "\n@code\n1\n@said\nFailed to stop cron.service: Access denied\n",
        ));
        rules
            .scripts
            .push(("journalctl -u 'cron.service'", "\n@log\nmorning\nevening\n"));
        rules.root_scripts = vec![("stop 'cron.service'", "\n@code\n0\n@said\n\n")];
    };
    let (before, window) = with_rule(Some(beat), rule, cx).await;
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Services", cx);
    works.window.until_seen("service cron", cx);
    works.window.right_click("service cron", cx);
    works.window.click_label("Show Log", cx);
    works.window.until_seen("log", cx);
    works.window.presses("escape", cx);
    works.window.let_time_pass(cx);
    works.window.right_click("service cron", cx);
    works.window.click_label("Stop…", cx);
    works.window.until_seen("act on it", cx);
    // Enter leaves it alone.
    works.window.presses("enter", cx);
    works.window.let_time_pass(cx);
    let stops = || {
        let scripts = before.server.scripts();
        scripts.iter().filter(|one| one.contains(" stop ")).count()
    };
    assert_eq!(stops(), 0);
    works.window.right_click("service cron", cx);
    works.window.click_label("Stop…", cx);
    works.window.until_seen("act on it", cx);
    works.window.click("act on it", cx);
    works.window.until_seen("act as root", cx);
    assert!(before.server.root_scripts().is_empty());
    works.window.click("act as root", cx);
    works.window.until_seen("become root", cx);
    works.window.click("become root", cx);
    works.window.until("the order", cx, |cx| {
        before.server.root_scripts().len() == 1 && !works.window.sees("act as root", cx)
    });
}

#[gpui_kit::test]
async fn a_disk_opens_in_the_files(cx: &mut TestAppContext) {
    let tree = server::sftp::Tree::default();
    tree.file("/home/me/mine.txt", "1");
    tree.file("/data/backup.tar", "1");
    let rule = |rules: &mut server::Rules| rules.files = Some(tree);
    let (_before, window) = with_rule(Some(beat), rule, cx).await;
    window.until_seen("file mine.txt", cx);
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Disks", cx);
    works.window.until_seen("disk /data", cx);
    works.window.right_click("disk /data", cx);
    works.window.click_label("Open in Files", cx);
    window.until_seen("file backup.tar", cx);
}

#[gpui_kit::test]
async fn a_window_that_nobody_sees_asks_nothing(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.waits("the figures", cx, cpu);
    cx.simulate_window_visibility_change(window.window, WindowVisibility::Hidden);
    window.until("the end", cx, |_| before.server.pulses()[1] == 0);
    cx.simulate_window_visibility_change(window.window, WindowVisibility::Visible);
    window.until("the pulse", cx, |_| before.server.pulses()[1] == 1);
    // The other window has eyes of its own.
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    cx.update(|cx| settings::change(cx, |choices| choices.shows_statistics = false));
    window.let_time_pass(cx);
    assert_eq!(before.server.pulses()[1], 1);
    cx.simulate_window_visibility_change(works.window.window, WindowVisibility::Hidden);
    window.until("the end", cx, |_| before.server.pulses()[1] == 0);
    cx.simulate_window_visibility_change(works.window.window, WindowVisibility::Visible);
    window.until("the pulse", cx, |_| before.server.pulses()[1] == 1);
}

#[gpui_kit::test]
async fn the_lists_listen_to_the_keyboard(cx: &mut TestAppContext) {
    let (before, window) = with(Some(beat), cx).await;
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Processes", cx);
    window.waits("the programs", cx, |this| this.programs().is_some());
    works.window.in_window(cx, |_, _| {});
    // From the field for the search as well.
    works.window.click("search statistics", cx);
    works.window.presses("down", cx);
    works.window.until_seen("end process", cx);
    works.window.presses("escape", cx);
    works.window.in_window(cx, |_, _| {});
    assert!(!works.window.sees("end process", cx));
    works.window.click("process count", cx);
    works.window.presses("end", cx);
    works.window.presses("delete", cx);
    works.window.until_seen("leave process", cx);
    works.window.presses("escape", cx);
    works.window.let_time_pass(cx);
    // So do services, and what can be done with one stands below.
    works.window.click("Services", cx);
    works.window.until_seen("service cron", cx);
    assert!(!works.window.sees("stop chosen", cx));
    works.window.presses("down", cx);
    // Whatever has failed comes first.
    works.window.until_seen("start chosen", cx);
    works.window.presses("down", cx);
    works.window.until_seen("stop chosen", cx);
    works.window.presses("home", cx);
    works.window.until_seen("start chosen", cx);
    works.window.presses("end", cx);
    works.window.presses("delete", cx);
    works.window.until_seen("act on it", cx);
    works.window.presses("escape", cx);
    works.window.let_time_pass(cx);
    works.window.presses("enter", cx);
    works.window.until_seen("log", cx);
    assert!(
        !before
            .server
            .scripts()
            .iter()
            .any(|one| one.contains(" stop "))
    );
}

#[gpui_kit::test]
async fn what_was_done_is_not_told_forever(cx: &mut TestAppContext) {
    let (_before, window) = with(Some(beat), cx).await;
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Processes", cx);
    window.waits("the programs", cx, |this| this.programs().is_some());
    works.window.click("process 7", cx);
    works.window.click("end process", cx);
    works.window.let_time_pass(cx);
    works.window.click("term process", cx);
    works.window.until_seen("process notice", cx);
    works.window.until("silence", cx, |cx| {
        cx.executor().advance_clock(Duration::from_secs(1));
        works.window.in_window(cx, |_, _| {});
        !works.window.sees("process notice", cx)
    });
    assert!(works.window.sees("about process", cx));
}

#[gpui_kit::test]
async fn a_password_that_nobody_has_checked_is_not_saved(cx: &mut TestAppContext) {
    let rule = |rules: &mut server::Rules| {
        rules.sudo = Some(server::Sudo {
            password: Some("master"),
            ..server::Sudo::default()
        });
    };
    let (before, window) = with_rule(Some(beat), rule, cx).await;
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    works.window.click("Processes", cx);
    window.waits("the programs", cx, |this| this.programs().is_some());
    works.window.right_click("process 8", cx);
    works.window.click_label("Force End…", cx);
    works.window.click("kill process", cx);
    works.window.until_seen("sudo password", cx);
    before.server.stay_away(true);
    before.server.hang_up();
    window.until("the loss", cx, |cx| {
        !matches!(
            window.view.read_with(cx, |view, cx| view.status(cx)),
            Some(rmote_core::Status::Works { .. })
        )
    });
    works.window.fill("sudo password", "mistyped", cx);
    works.window.click("become root", cx);
    works.window.until_seen("root refused", cx);
    let list = before.vault.rules().unwrap();
    assert!(
        !list
            .entries()
            .iter()
            .any(|one| matches!(one, rmote_core::Entry::Root { .. }))
    );
}

#[gpui_kit::test]
async fn the_server_of_another_pane_keeps_its_history_and_hears(cx: &mut TestAppContext) {
    let tree = server::sftp::Tree::default();
    tree.file("/home/me/mine.txt", "1");
    tree.file("/data/backup.tar", "1");
    let rule = |rules: &mut server::Rules| rules.files = Some(tree);
    let (_before, window) = with_rule(Some(beat), rule, cx).await;
    window.until_seen("file mine.txt", cx);
    let first = window.statistics(cx).entity_id();
    window.keys("ctrl-shift-y", cx);
    let works = window.works(cx);
    // Another connection, in a pane of the same tab.
    let address = window.hosts(cx).hosts()[0].address.clone();
    let other = rmote_core::Host::new("db-main".to_owned(), address);
    window.change(rmote_core::Change::Put(other), cx);
    window.in_window(cx, |window, cx| {
        window.dispatch_action(Box::new(rmote::actions::SplitRightWith), cx);
    });
    window.types("db-main", cx);
    window.let_time_pass(cx);
    window.keys("enter", cx);
    window.shells(2, cx);
    window.until("the other one", cx, |cx| {
        window.statistics(cx).entity_id() != first
    });
    let pane = window.pane(cx);
    works.window.click("Disks", cx);
    works.window.until_seen("disk /data", cx);
    works.window.right_click("disk /data", cx);
    works.window.click_label("Open in Files", cx);
    window.until_seen("file backup.tar", cx);
    assert_ne!(window.pane(cx), pane);
    assert_eq!(window.statistics(cx).entity_id(), first);
}
