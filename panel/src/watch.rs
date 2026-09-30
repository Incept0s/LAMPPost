//! Looks at everything the window shows - modules, database instances, apps,
//! an update of the program, the power supply - on its own thread, and wakes
//! the window only when something changed. An idle window then draws nothing:
//! looking at PID files and /proc costs next to nothing, drawing the window
//! costs far more.
use crate::{addons, apps, databases, modules, power, settings};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// Every 1.5 seconds, or 5 on battery; `changed` runs on this thread.
pub fn spawn(changed: impl Fn() + Send + 'static) {
    // the first reading before the window logs its poll interval
    power::set_battery(power::on_battery());
    std::thread::Builder::new()
        .name("state-watch".into())
        .spawn(move || {
            let mut state = State { modules: modules::all(), databases: Vec::new(), apps: Vec::new() };
            let mut power_checked = Instant::now();
            let mut last = None;
            loop {
                if power_checked.elapsed() >= power::CHECK_EVERY {
                    power::set_battery(power::on_battery());
                    power_checked = Instant::now();
                }
                let now = state.fingerprint();
                if last != Some(now) {
                    last = Some(now);
                    changed();
                }
                std::thread::sleep(power::pace(Duration::from_millis(1500), Duration::from_secs(5)));
            }
        })
        .ok();
}

/// The watcher's own copies, so it never waits for the window.
struct State {
    modules: Vec<modules::Module>,
    databases: Vec<databases::Instance>,
    apps: Vec<apps::WebApp>,
}

impl State {
    fn fingerprint(&mut self) -> u64 {
        let mut h = DefaultHasher::new();
        for module in &mut self.modules {
            module.refresh();
            (module.key, &module.pids).hash(&mut h);
        }
        let db = addons::state("db");
        if db == addons::Addon::Ready {
            // containers come from their own watcher (Podman is not cheap)
            databases::refresh(&mut self.databases, &HashSet::new());
            for i in &self.databases {
                (&i.name, i.pid, &i.engine, i.port, i.autostart, &i.version, &i.last_backup).hash(&mut h);
            }
        }
        db.hash(&mut h);
        let node = addons::state("node");
        if node == addons::Addon::Ready {
            apps::refresh(&mut self.apps);
            for a in &self.apps {
                (&a.name, a.pid, &a.path, a.port, &a.command, &a.node, a.autostart).hash(&mut h);
            }
        }
        node.hash(&mut h);
        (settings::program_replaced(), power::battery()).hash(&mut h);
        h.finish()
    }
}
