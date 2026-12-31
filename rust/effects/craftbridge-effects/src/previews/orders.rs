//! Frames, exports and compositors that come and go in any order, one step at a time, beside what truly takes the memory of a
//! phone of 40 items. No step may leave more given out than the phone has, or keep from others what nobody takes.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};

use super::*;
use crate::exporter::PooledExporter;
use crate::exporter::tests::{Cache, ITEM, admit_while, claimed, left_beside, look_again, settle};

const PHONE: usize = 40;

/// How many looks at the figure a preview goes on for beside an export that is weighed.
const PLAYS_FOR: usize = 60;

/// How often an export that waits is asked whether it is still wanted before it is not: more than it looks at the caches.
const WANTED_FOR: usize = 5;

static CACHES: Accountant = Accountant::new(PHONE * ITEM);
static WORLD: Mutex<World> = Mutex::new(World { engines: Vec::new(), exports: [0; 2], looks: 0 });
/// One walk at a time.
static WALKS: Mutex<()> = Mutex::new(());

/// What truly takes the memory, but for the caches.
struct World {
    engines: Vec<Engine>,
    /// What each export holds.
    exports: [usize; 2],
    looks: usize,
}

struct Engine {
    drawn: Arc<Drawn>,
    /// What its compositor keeps, and what a frame under way takes past that.
    keeps: usize,
    draws: usize,
    /// The frames that go on as an export is weighed.
    plays: usize,
}

impl World {
    fn taken(&self) -> usize {
        self.engines.iter().map(|engine| engine.keeps + engine.draws).chain(self.exports).sum()
    }

    /// The previews go on by a part of a frame. The second begins one as the first has ended its own.
    fn goes_on(&mut self) {
        self.looks += 1;
        for (n, engine) in self.engines.iter_mut().enumerate().filter(|(_, engine)| engine.plays > 0) {
            let mut turn = engine.drawn.turn();
            match (self.looks + 3 * n) % 6 {
                0 if turn.begins((engine.plays * ITEM) as u64, 0, u64::MAX) => engine.draws = engine.plays.saturating_sub(engine.keeps),
                3 if turn.draws => {
                    engine.keeps = engine.keeps.max(engine.plays.div_ceil(3));
                    engine.draws = 0;
                    turn.ends();
                }
                4 if self.looks > PLAYS_FOR => (engine.plays, turn.drew) = (0, None),
                _ => {}
            }
        }
    }
}

fn one_walk() -> MutexGuard<'static, ()> {
    WALKS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn world() -> MutexGuard<'static, World> {
    WORLD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn figure() -> Result<u64, String> {
    let taken = {
        let mut world = world();
        world.goes_on();
        world.taken()
    };
    crate::exporter::tests::phone(PHONE.saturating_sub(taken), &CACHES)
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// An engine has a frame of so many items to draw.
    Frame(usize, usize),
    /// Both have, at once.
    Frames([usize; 2]),
    Rests(usize),
    LetsGo(usize),
    /// Its compositor goes and another comes, or the engine closes and another opens.
    Goes(usize),
    Closes(usize),
    /// An export of so many items is weighed as the engines play frames of so many, or rest.
    Begins(usize, usize, [usize; 2]),
    /// It holds so many halves of what it was let in with.
    Holds(usize, usize),
    Reports(usize),
    Ends(usize),
    /// The caches take on all they are let.
    Fill,
}
use Step::*;

struct Walk {
    previews: Vec<Previews>,
    exports: [Option<PooledExporter>; 2],
    cache: Arc<Cache>,
    /// Whether nothing was missing from the figure as the first of the exports under way was let in.
    all_showed: bool,
}

fn engine(n: usize) -> Previews {
    let previews = Previews::on(&CACHES, figure);
    compositor_comes(&previews, n);
    previews
}

fn compositor_comes(previews: &Previews, n: usize) {
    previews.begin(move || world().engines[n].keeps = 0);
}

impl Walk {
    fn begin() -> Self {
        settle(&CACHES);
        let previews: Vec<_> = (0..2).map(engine).collect();
        let engines = previews.iter().map(|previews| Engine { drawn: Arc::clone(&previews.0), keeps: 0, draws: 0, plays: 0 }).collect();
        *world() = World { engines, exports: [0; 2], looks: 0 };
        Self { previews, exports: [None, None], cache: Cache::of(0, &CACHES), all_showed: false }
    }

    /// Has each of these engines draw a frame, all of them at once: the GPU or, where that has no room for it, the CPU. Answers
    /// what is wrong as the GPU draws them.
    fn draws(&self, frames: &[(usize, usize)]) -> Option<String> {
        let on_the_gpu = |&(n, need): &(usize, usize)| {
            let bytes = (need * ITEM) as u64;
            let drawing = self.previews[n].takes(bytes, 0);
            if drawing.is_none() {
                self.previews[n].has_the_compositor_let_go();
                drop(self.previews[n].takes_on_the_cpu(bytes, 0));
            }
            drawing.map(|drawing| (n, need, drawing))
        };
        let drawn: Vec<_> = frames.iter().filter_map(on_the_gpu).collect();
        for (n, need, _) in &drawn {
            let engine = &mut world().engines[*n];
            engine.draws = need.saturating_sub(engine.keeps);
        }
        let wrong = self.more_than_there_is();
        for (n, need, drawing) in drawn {
            {
                let engine = &mut world().engines[n];
                (engine.keeps, engine.draws) = (engine.keeps.max(need.div_ceil(3)), 0);
            }
            drop(drawing);
        }
        wrong
    }

    /// What is wrong once `step` is taken, or as it was.
    fn takes(&mut self, step: Step) -> Option<String> {
        let mut wrong = None;
        match step {
            Frame(n, need) => wrong = self.draws(&[(n, need)]),
            Frames([one, other]) => wrong = self.draws(&[(0, one), (1, other)]),
            Rests(n) => self.previews[n].0.turn().drew = None,
            LetsGo(n) => drop(self.previews[n].has_the_compositor_let_go()),
            Goes(n) => {
                self.previews[n].end();
                world().engines[n].keeps = 0;
                compositor_comes(&self.previews[n], n);
            }
            Closes(n) => {
                self.previews[n] = engine(n);
                let engine = &mut world().engines[n];
                (engine.drawn, engine.keeps) = (Arc::clone(&self.previews[n].0), 0);
            }
            Begins(export, items, plays) if self.exports[export].is_none() => {
                for (n, need) in plays.into_iter().enumerate() {
                    if need > 0 {
                        wrong = wrong.or(self.draws(&[(n, need)]));
                    } else {
                        self.previews[n].0.turn().drew = None;
                    }
                }
                let alone = self.exports.iter().all(Option::is_none);
                {
                    let mut world = world();
                    world.looks = 0;
                    world.engines.iter_mut().zip(plays).for_each(|(engine, need)| engine.plays = need);
                }
                let asked = AtomicUsize::new(0);
                let export = &mut self.exports[export];
                *export = admit_while(&CACHES, figure, Some(Duration::from_secs(6)), items, &mut |_, _| {
                    world().engines.iter().any(|engine| engine.plays > 0) || alone && asked.fetch_add(1, SeqCst) < WANTED_FOR
                })
                .ok();
                if export.is_some() && alone {
                    self.all_showed = plays == [0; 2];
                }
                let mut world = world();
                for engine in &mut world.engines {
                    if engine.draws > 0 {
                        (engine.keeps, engine.draws) = (engine.keeps.max(engine.plays.div_ceil(3)), 0);
                        engine.drawn.turn().ends();
                    }
                    engine.plays = 0;
                }
            }
            Begins(..) => {}
            Holds(n, halves) => world().exports[n] = self.exports[n].as_ref().map_or(0, |export| claimed(export) / ITEM * halves / 2),
            Reports(n) => {
                if let Some(export) = &self.exports[n] {
                    look_again(export);
                }
            }
            Ends(n) => {
                world().exports[n] = 0;
                self.exports[n] = None;
            }
            Fill => {
                // Past what there is the figure says nothing.
                while figure().is_ok_and(|left| left >= ITEM as u64) {
                    if !self.cache.takes_on_another(&CACHES) {
                        break;
                    }
                }
            }
        }
        CACHES.balance();
        wrong.or_else(|| self.more_than_there_is()).or_else(|| self.given_out_wrongly(step))
    }

    fn more_than_there_is(&self) -> Option<String> {
        let (taken, cached) = (world().taken(), self.cache.items());
        (taken + cached > PHONE).then(|| format!("{taken} are taken and the caches hold {cached}"))
    }

    /// Whether what may be taken with no further look is more than there is, or what is left less.
    fn given_out_wrongly(&self, step: Step) -> Option<String> {
        let left = usize::try_from(left_beside(&CACHES)?).unwrap_or(usize::MAX) / ITEM;
        let claims: usize = self.exports.iter().flatten().map(|export| claimed(export) / ITEM).sum();
        // With no export under way the caches are kept off the places of those that go on alone.
        let beside_one = self.exports.iter().any(Option::is_some);
        let stands = |turn: &Turn| beside_one || turn.stands && turn.goes_on();
        let place = |turn: &Turn| if stands(turn) { turn.place as usize / ITEM } else { 0 };
        let places: Vec<_> = self.previews.iter().map(|previews| place(&previews.0.turn())).collect();
        let world = world();
        let may: usize = places.iter().zip(&world.engines).map(|(place, engine)| engine.keeps.max(*place)).sum();
        let said = |what: &str| Some(format!("{what}: exports may take {claims}, the previews' places are {places:?}, and {left} are left"));
        // A third of a frame is seldom a whole number of items.
        if claims + may + left > PHONE + 2 {
            return said("more than there is");
        }
        // All that was missing has shown once an export that holds nothing has looked.
        let shows = matches!(step, Reports(n) if self.exports[n].is_some()) && self.all_showed && world.exports == [0; 2];
        if shows && claims + may + left + 4 < PHONE { said("kept for nobody") } else { None }
    }
}

/// The first of the `steps` that goes wrong, and how.
fn wrong(steps: &[Step]) -> Option<(usize, String)> {
    let mut walk = Walk::begin();
    steps.iter().enumerate().find_map(|(n, step)| walk.takes(*step).map(|wrong| (n, wrong)))
}

/// The same with the steps left out that it goes wrong without.
fn shortest(mut steps: Vec<Step>) -> Vec<Step> {
    let mut n = 0;
    while n < steps.len() {
        let mut fewer = steps.clone();
        fewer.remove(n);
        if wrong(&fewer).is_some() { steps = fewer } else { n += 1 }
    }
    steps
}

/// The same numbers for the same seed, on every machine.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % end
    }

    fn one_of(&mut self, items: &[usize]) -> usize {
        items[self.below(items.len())]
    }

    fn step(&mut self) -> Step {
        const FRAMES: [usize; 5] = [4, 8, 12, 20, 30];
        let n = self.below(2);
        match self.below(18) {
            0..=4 => Frame(n, self.one_of(&FRAMES)),
            5 => Frames([self.one_of(&FRAMES), self.one_of(&FRAMES)]),
            6 | 7 => Rests(n),
            8 => LetsGo(n),
            9 => Goes(n),
            10 => Closes(n),
            11 | 12 => Begins(n, self.one_of(&[4, 8, 14, 22]), [(); 2].map(|()| self.one_of(&[0, 0, 4, 8, 12]))),
            13 => Holds(n, self.below(3)),
            14 => Reports(n),
            15 | 16 => Ends(n),
            _ => Fill,
        }
    }
}

/// What each of these does is one thing that a sum kept by hand has wrong.
#[test]
fn what_previews_take_is_in_the_sums_of_exports_once_and_goes_with_them() {
    let _one_at_a_time = one_walk();
    let orders: [(&str, &[Step]); 11] = [
        ("an export let in on what small frames left, and a large one again", &[Frame(0, 30), Begins(0, 14, [4, 0]), Frame(0, 30)]),
        ("two previews that draw in turn", &[Begins(0, 22, [12, 8]), Frames([12, 8])]),
        ("two of them with no export", &[Frames([30, 20])]),
        ("a frame drawn again once the caches have filled", &[Frame(0, 20), Fill, Frame(0, 20)]),
        ("a look between two frames", &[Begins(0, 22, [0; 2]), Ends(0), Begins(1, 14, [12, 0]), Reports(1)]),
        ("one that lets go of what was missing beside another's place", {
            &[Begins(0, 22, [0; 2]), Ends(0), Frame(0, 18), Begins(1, 14, [0; 2]), Frame(1, 8), LetsGo(0), Reports(1)]
        }),
        ("a compositor that goes", &[Begins(0, 14, [0; 2]), Frame(0, 12), Goes(0), Reports(0)]),
        ("one that goes as the export was let in beside it", &[Frame(0, 20), Begins(0, 14, [0; 2]), Goes(0), Reports(0)]),
        ("an engine that closes", &[Begins(0, 14, [0; 2]), Frame(0, 12), Closes(0), Reports(0)]),
        ("a second export beside a preview that plays", &[Begins(0, 14, [0; 2]), Begins(1, 14, [4, 12]), Reports(0)]),
        ("one that rests as others are weighed", &[Begins(0, 8, [0; 2]), Frame(0, 12), Begins(1, 14, [0; 2]), Ends(1), Reports(0)]),
    ];
    let wrong: Vec<_> = orders.into_iter().filter_map(|(what, steps)| wrong(steps).map(|(_, how)| (what, how))).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn no_order_gives_out_more_than_there_is_or_keeps_what_nobody_takes() {
    let _one_at_a_time = one_walk();
    for seed in 1..=150 {
        let mut numbers = Numbers(u64::wrapping_mul(seed, 0x9E37_79B9_7F4A_7C15) | 1);
        let steps: Vec<_> = (0..14).map(|_| numbers.step()).collect();
        if let Some((last, _)) = wrong(&steps) {
            let short = shortest(steps[..=last].to_vec());
            panic!("order {seed}, {short:?}: {:?}", wrong(&short));
        }
    }
}
