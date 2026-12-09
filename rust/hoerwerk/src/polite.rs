//! Polite use of the shops' and community services' catalogs (Audible, Audnexus, BookBeat, MusicBrainz): every
//! request to them passes through here and keeps a distance to the one before.
//!
//! Three kinds of work ask, told apart by the thread that asks:
//! * **someone is waiting** (a page of the web interface): a short distance only, the answer is needed now;
//! * **new books** (the inbox workers): a little more distance;
//! * **background** (ratings, tidying the library, followed authors, discover lists, requests): a steady trickle
//!   with a fixed rate per hour and a cap per day – a library with thousands of books is looked at over days, not
//!   in one burst, and once the day's share is used the rest waits for the next day.
//!
//! MusicBrainz asks for at most one request per second from one address, whoever asks.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    Interactive,
    Work,
    Background,
}

#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub group: &'static str,
    /// seconds between two requests of this group, per kind of work
    pub interactive: f64,
    pub work: f64,
    pub background: f64,
    /// background requests per calendar day (UTC); 0 = no cap
    pub daily: u32,
    /// one distance for every kind of work together (MusicBrainz)
    pub shared: bool,
}

const AUDIBLE: Rule = Rule {
    group: "Audible",
    interactive: 0.25,
    work: 1.0,
    background: 6.0, // 600 an hour
    daily: 5000,
    shared: false,
};
const AUDNEXUS: Rule = Rule {
    group: "Audnexus",
    interactive: 0.5,
    work: 2.0,
    background: 10.0, // 360 an hour
    daily: 2000,
    shared: false,
};
const BOOKBEAT: Rule = Rule {
    group: "BookBeat",
    interactive: 0.5,
    work: 2.0,
    background: 15.0, // 240 an hour
    daily: 1000,
    shared: false,
};
const MUSICBRAINZ: Rule = Rule {
    group: "MusicBrainz",
    interactive: 1.1,
    work: 1.1,
    background: 1.1,
    daily: 0,
    shared: true,
};

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.rsplit_once('@').map_or(auth, |x| x.1);
    host.split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// The rule for an address, None for hosts that are not catalogs (covers, indexers, archive.org …).
pub fn rule_for(url: &str) -> Option<Rule> {
    let host = host_of(url);
    let under = |base: &str| host == base || host.ends_with(&format!(".{base}"));
    let audible = host
        .strip_prefix("api.audible.")
        .or_else(|| host.strip_prefix("www.audible."))
        .or_else(|| host.strip_prefix("audible."))
        .is_some_and(|tld| crate::audible::REGIONS.iter().any(|r| r.1 == tld));
    if audible {
        Some(AUDIBLE)
    } else if under("audnex.us") {
        Some(AUDNEXUS)
    } else if under("bookbeat.com") {
        Some(BOOKBEAT)
    } else if under("musicbrainz.org") {
        Some(MUSICBRAINZ)
    } else {
        None
    }
}

thread_local! {
    static OVERRIDE: std::cell::Cell<Option<Class>> = const { std::cell::Cell::new(None) };
}

/// The kind of work of the current thread: the web server's threads wait for an answer, the inbox workers
/// ("io-1", "encode-2" …) handle new books, every other thread is background.
pub fn current() -> Class {
    if let Some(c) = OVERRIDE.with(|o| o.get()) {
        return c;
    }
    let th = std::thread::current();
    let name = th.name().unwrap_or("");
    // tokio names its threads "tokio-rt-worker" (older versions: "tokio-runtime-worker"), blocking ones included
    if name.starts_with("tokio-") {
        Class::Interactive
    } else if crate::engine::QUEUES.iter().any(|q| {
        name.strip_prefix(q)
            .and_then(|r| r.strip_prefix('-'))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    }) {
        Class::Work
    } else {
        Class::Background
    }
}

/// Run `f` as the given kind of work on this thread.
pub fn as_class<T>(class: Class, f: impl FnOnce() -> T) -> T {
    let before = OVERRIDE.with(|o| o.replace(Some(class)));
    let out = f();
    OVERRIDE.with(|o| o.set(before));
    out
}

/// The book-keeping of all groups: when each kind of work may ask next, and how much of the day is used.
#[derive(Default)]
pub struct Gate {
    next: HashMap<(&'static str, Option<Class>), f64>,
    day: HashMap<&'static str, (i64, u32)>,
}

pub enum Slot {
    /// may ask at this time (seconds since the epoch)
    At(f64),
    /// the background share of the day is used up
    DayUsed,
}

impl Gate {
    pub fn reserve(&mut self, rule: &Rule, class: Class, now: f64) -> Slot {
        if class == Class::Background && rule.daily > 0 {
            let today = (now / 86400.0).floor() as i64;
            let used = self.day.entry(rule.group).or_insert((today, 0));
            if used.0 != today {
                *used = (today, 0);
            }
            if used.1 >= rule.daily {
                return Slot::DayUsed;
            }
            used.1 += 1;
        }
        let gap = match class {
            Class::Interactive => rule.interactive,
            Class::Work => rule.work,
            Class::Background => rule.background,
        };
        let key = (rule.group, (!rule.shared).then_some(class));
        let next = self.next.entry(key).or_insert(0.0);
        let at = next.max(now);
        *next = at + gap;
        Slot::At(at)
    }

    /// Background requests left today in a group.
    #[cfg(test)]
    pub fn left_today(&self, rule: &Rule, now: f64) -> u32 {
        let today = (now / 86400.0).floor() as i64;
        match self.day.get(rule.group) {
            Some((d, used)) if *d == today => rule.daily.saturating_sub(*used),
            _ => rule.daily,
        }
    }
}

static GATE: std::sync::LazyLock<Mutex<Gate>> = std::sync::LazyLock::new(|| Mutex::new(Gate::default()));
static TOLD: Mutex<Vec<(&'static str, i64)>> = Mutex::new(Vec::new());

/// Wait for this request's turn. Err when the address belongs to a catalog whose background share of the day is
/// used up (the caller tries again later, like when the service does not answer).
pub fn wait(url: &str) -> Result<(), String> {
    let Some(rule) = rule_for(url) else {
        return Ok(());
    };
    let class = current();
    let now = crate::text::now();
    let slot = GATE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .reserve(&rule, class, now);
    match slot {
        Slot::At(at) => {
            if at > now {
                std::thread::sleep(Duration::from_secs_f64(at - now));
            }
            Ok(())
        }
        Slot::DayUsed => {
            let today = (now / 86400.0).floor() as i64;
            let first = {
                let mut told = TOLD.lock().unwrap_or_else(|p| p.into_inner());
                let fresh = !told.contains(&(rule.group, today));
                if fresh {
                    told.retain(|(g, _)| *g != rule.group);
                    told.push((rule.group, today));
                }
                fresh
            };
            let msg = crate::text::t(
                "{source}: Tagesanteil für Abfragen im Hintergrund erreicht – es geht morgen weiter",
                &[("source", rule.group)],
            );
            if first {
                crate::text::info("Netz", &msg);
            }
            Err(msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_are_recognised_and_other_hosts_left_alone() {
        assert_eq!(
            rule_for("https://api.audible.de/1.0/catalog/products?x=1")
                .unwrap()
                .group,
            "Audible"
        );
        assert_eq!(rule_for("https://www.audible.co.uk/pd/B0X").unwrap().group, "Audible");
        assert_eq!(
            rule_for("https://api.audnex.us/books/B0X/chapters").unwrap().group,
            "Audnexus"
        );
        assert_eq!(
            rule_for("https://api.bookbeat.com/api/books/1").unwrap().group,
            "BookBeat"
        );
        assert_eq!(
            rule_for("https://musicbrainz.org/ws/2/release").unwrap().group,
            "MusicBrainz"
        );
        assert!(rule_for("https://m.media-amazon.com/images/I/51abc.jpg").is_none());
        assert!(rule_for("https://archive.org/download/x").is_none());
        assert!(rule_for("https://audible.evil.example.com/").is_none());
        assert!(rule_for("https://notaudnex.us/").is_none());
    }

    #[test]
    fn background_keeps_its_distance_and_someone_waiting_is_not_slowed_by_it() {
        let mut g = Gate::default();
        let at = |s: Slot| match s {
            Slot::At(t) => t,
            Slot::DayUsed => panic!("day used"),
        };
        assert_eq!(at(g.reserve(&AUDIBLE, Class::Background, 100.0)), 100.0);
        assert_eq!(at(g.reserve(&AUDIBLE, Class::Background, 100.0)), 106.0);
        assert_eq!(at(g.reserve(&AUDIBLE, Class::Background, 101.0)), 112.0);
        // a page that waits for an answer goes first, with its own short distance
        assert_eq!(at(g.reserve(&AUDIBLE, Class::Interactive, 101.0)), 101.0);
        assert_eq!(at(g.reserve(&AUDIBLE, Class::Interactive, 101.0)), 101.25);
        // another catalog has its own line
        assert_eq!(at(g.reserve(&AUDNEXUS, Class::Background, 101.0)), 101.0);
        // MusicBrainz: one line for everybody
        assert_eq!(at(g.reserve(&MUSICBRAINZ, Class::Interactive, 200.0)), 200.0);
        assert_eq!(at(g.reserve(&MUSICBRAINZ, Class::Background, 200.0)), 201.1);
    }

    #[test]
    fn the_background_share_of_a_day_ends_and_comes_back_the_next_day() {
        let mut g = Gate::default();
        let day = 20_000.0 * 86400.0;
        for _ in 0..BOOKBEAT.daily {
            assert!(matches!(g.reserve(&BOOKBEAT, Class::Background, day), Slot::At(_)));
        }
        assert!(matches!(
            g.reserve(&BOOKBEAT, Class::Background, day + 10.0),
            Slot::DayUsed
        ));
        assert_eq!(g.left_today(&BOOKBEAT, day + 10.0), 0);
        // someone waiting is not refused
        assert!(matches!(
            g.reserve(&BOOKBEAT, Class::Interactive, day + 10.0),
            Slot::At(_)
        ));
        assert!(matches!(
            g.reserve(&BOOKBEAT, Class::Background, day + 86400.0),
            Slot::At(_)
        ));
    }

    #[test]
    fn the_kind_of_work_follows_the_thread() {
        let name = |n: &str| {
            std::thread::Builder::new()
                .name(n.into())
                .spawn(current)
                .unwrap()
                .join()
                .unwrap()
        };
        assert_eq!(name("tokio-runtime-worker"), Class::Interactive);
        assert_eq!(name(&format!("{}-1", crate::engine::QUEUES[0])), Class::Work);
        assert_eq!(name("library-ratings"), Class::Background);
        assert_eq!(name("discover-warm"), Class::Background);
        assert_eq!(as_class(Class::Interactive, current), Class::Interactive);
    }

    #[test]
    fn the_web_servers_threads_wait_for_an_answer() {
        // the runtime as main() builds it: its workers and its blocking threads (spawn_blocking) serve the pages
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (worker, blocking) = rt.block_on(async {
            let worker = tokio::spawn(async { current() }).await.unwrap();
            let blocking = tokio::task::spawn_blocking(current).await.unwrap();
            (worker, blocking)
        });
        assert_eq!(worker, Class::Interactive);
        assert_eq!(blocking, Class::Interactive);
    }
}
