//! The threads around the core: device events, drawing and modules all come together in one channel.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Instant;

use keydeck_device::Surface;
use keydeck_render::{Renderer, Still};

use crate::core::{Core, Input, Job, Output};
use crate::message::{FromModule, Instance, ToModule};
use crate::Config;

enum Mail {
    /// With the time when it happened, so that a busy engine does not change a gesture.
    Input(Input, Instant),
    Stop,
}

/// How a module sends its messages.
#[derive(Clone)]
pub struct Outbox(Sender<Mail>);

impl Outbox {
    /// An outbox without an engine, for the tests of a module.
    pub fn for_test() -> (Self, Receiver<FromModule>) {
        let (tx, rx) = channel();
        let (messages, message_rx) = channel();
        std::thread::spawn(move || {
            for mail in rx {
                if let Mail::Input(Input::Module(message), _) = mail {
                    let _ = messages.send(message);
                }
            }
        });
        (Self(tx), message_rx)
    }

    pub fn send(&self, message: FromModule) {
        let _ = self
            .0
            .send(Mail::Input(Input::Module(message), Instant::now()));
    }
}

/// A module that is part of this program. It gets its own thread, and must return when the
/// inbox closes.
pub struct StartModule {
    pub name: &'static str,
    /// The key types, as "name.type".
    pub types: &'static [&'static str],
    pub run: fn(Receiver<ToModule>, Outbox),
}

/// The engine while it runs.
pub struct Running {
    mail: Sender<Mail>,
    thread: JoinHandle<()>,
}

impl Running {
    pub fn set_calm(&self, on: bool) {
        let _ = self.mail.send(Mail::Input(Input::Calm(on), Instant::now()));
    }

    /// True when the engine ended by itself, which is a fault.
    pub fn stopped(&self) -> bool {
        self.thread.is_finished()
    }

    /// Makes the keys black and gives the device free.
    pub fn stop(self) -> anyhow::Result<()> {
        let _ = self.mail.send(Mail::Stop);
        self.thread
            .join()
            .map_err(|_| anyhow::anyhow!("the engine stopped because of a fault"))
    }
}

pub fn start(
    mut surface: Box<dyn Surface>,
    config: Config,
    modules: Vec<StartModule>,
) -> anyhow::Result<Running> {
    let core = Core::new(config, surface.info(), Instant::now())?;
    let events = surface
        .take_events()
        .ok_or_else(|| anyhow::anyhow!("another part already has the events of the keypad"))?;
    let (mail, inbox) = channel();

    let to_engine = mail.clone();
    spawn("device-events", move || {
        for event in events {
            let input = Mail::Input(Input::Device(event), Instant::now());
            if to_engine.send(input).is_err() {
                return;
            }
        }
    })?;

    let (jobs, job_rx) = channel::<Work>();
    let to_engine = mail.clone();
    spawn("render", move || render(&job_rx, &to_engine))?;

    let mut outs = BTreeMap::new();
    for module in modules {
        let (tx, rx) = channel();
        let (run, outbox) = (module.run, Outbox(mail.clone()));
        spawn(module.name, move || run(rx, outbox))?;
        outs.insert(module.name.to_string(), tx);
    }

    let thread = spawn("engine", move || {
        engine(core, surface.as_ref(), &inbox, &jobs, &outs);
    })?;
    Ok(Running { mail, thread })
}

fn spawn(name: &str, run: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(run)
}

fn engine(
    mut core: Core,
    surface: &dyn Surface,
    inbox: &Receiver<Mail>,
    jobs: &Sender<Work>,
    modules: &BTreeMap<String, Sender<ToModule>>,
) {
    let apply = |outputs: Vec<Output>| {
        for output in outputs {
            match output {
                Output::Show(button, picture) => {
                    if let Err(e) = surface.show(button, picture) {
                        log::warn!("key {}: {e:#}", button + 1);
                    }
                }
                Output::Send { module, message } => {
                    if modules
                        .get(&module)
                        .is_none_or(|m| m.send(message).is_err())
                    {
                        log::warn!("the module {module} does not run");
                    }
                }
                Output::Render(job) => {
                    if jobs.send(Work::Show(job)).is_err() {
                        log::warn!("the drawing thread does not run");
                    }
                }
                Output::Prepare(job) => {
                    let _ = jobs.send(Work::Prepare(job));
                }
            }
        }
    };
    loop {
        let mail = match core.next_deadline() {
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => inbox.recv_timeout(t.saturating_duration_since(Instant::now())),
        };
        match mail {
            Ok(Mail::Input(input, time)) => {
                // What was due before this input goes first.
                if core.next_deadline().is_some_and(|t| t <= time) {
                    apply(core.tick(time));
                }
                apply(core.handle(input, time));
            }
            Err(RecvTimeoutError::Timeout) => apply(core.tick(Instant::now())),
            Ok(Mail::Stop) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    log::info!("{:?}", surface.stats());
    apply(core.all_black());
}

enum Work {
    Show(Job),
    Prepare(Job),
}

/// Draws in its own thread, because a slow picture must not delay a key push.
fn render(work: &Receiver<Work>, engine: &Sender<Mail>) {
    let mut renderer = Renderer::new();
    let mut waiting: VecDeque<Job> = VecDeque::new();
    // The pictures to prepare, one at a time, so that a picture for the screen never waits long.
    let mut later: Vec<(Still, u16, u16)> = Vec::new();
    loop {
        let first = if waiting.is_empty() && later.is_empty() {
            match work.recv() {
                Ok(work) => Some(work),
                Err(_) => return,
            }
        } else {
            None
        };
        for work in first.into_iter().chain(work.try_iter()) {
            match work {
                Work::Show(job) => add_job(&mut waiting, job),
                Work::Prepare(job) => {
                    let size = (job.width, job.height);
                    later = job
                        .source
                        .into_stills()
                        .map(|s| (s, size.0, size.1))
                        .collect();
                }
            }
        }
        let Some(job) = waiting.pop_front() else {
            if let Some((still, width, height)) = later.pop() {
                if let Err(e) = renderer.prepare(&still, width, height) {
                    log::warn!("a prepared picture is wrong: {e:#}");
                }
            }
            continue;
        };
        match renderer.render(&job.source, job.width, job.height) {
            Ok(rendered) => {
                let input = Input::Rendered {
                    instance: job.instance,
                    version: job.version,
                    asked: job.asked,
                    rendered,
                };
                if engine.send(Mail::Input(input, Instant::now())).is_err() {
                    return;
                }
            }
            Err(e) => {
                let Instance(n) = job.instance;
                log::warn!("the picture of instance {n} is wrong: {e:#}");
            }
        }
    }
}

/// Only the newest picture of an instance waits. It keeps the place of the older one.
fn add_job(waiting: &mut VecDeque<Job>, job: Job) {
    match waiting.iter_mut().find(|j| j.instance == job.instance) {
        Some(old) => *old = job,
        None => waiting.push_back(job),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keydeck_render::{Frame, Source};

    #[test]
    fn a_newer_job_replaces_the_older_one() {
        let job = |n, version| Job {
            instance: Instance(n),
            version,
            asked: Instant::now(),
            source: Source::svg(""),
            width: 1,
            height: 1,
        };
        let mut waiting = VecDeque::new();
        for (n, version) in [(1, 1), (2, 2), (1, 3)] {
            add_job(&mut waiting, job(n, version));
        }
        let left: Vec<u64> = waiting.iter().map(|j| j.version).collect();
        assert_eq!(left, [3, 2]);
    }

    #[test]
    fn a_picture_for_the_screen_goes_before_the_prepared_ones() {
        let svg = |n: u32| {
            format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'><rect width='{n}' height='9' fill='red'/></svg>")
        };
        let frames = (0..500)
            .map(|n| Frame {
                picture: Still::Svg(svg(n)),
                millis: 34,
            })
            .collect();
        let job = |version, source| Job {
            instance: Instance(1),
            version,
            asked: Instant::now(),
            source,
            width: 118,
            height: 118,
        };
        let animation = Source::Animation {
            frames,
            calm: None,
            restart: true,
        };
        let (work, work_rx) = channel();
        let (mail, answers) = channel();
        work.send(Work::Prepare(job(1, animation))).unwrap();
        work.send(Work::Show(job(2, Source::svg(svg(9))))).unwrap();
        drop(work);
        let begin = Instant::now();
        let thread = std::thread::spawn(move || {
            render(&work_rx, &mail);
            begin.elapsed()
        });
        // The only answer is the one for the screen.
        let Ok(Mail::Input(Input::Rendered { version, .. }, at)) = answers.recv() else {
            panic!("there is no picture");
        };
        assert_eq!(version, 2);
        assert!(answers.recv().is_err());
        assert!(at - begin < thread.join().unwrap() / 2);
    }
}
