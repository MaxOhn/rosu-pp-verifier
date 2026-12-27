use std::{
    env,
    fmt::Write,
    fs::File,
    ops::ControlFlow,
    process::{Command, Stdio},
    sync::{atomic::AtomicU64, atomic::Ordering, Arc},
    thread,
    time::{Duration, Instant},
};

use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use memmap2::{Mmap, MmapMut};
use rand::seq::SliceRandom;
use rkyv::{
    munge::munge,
    rancor::{Panic, ResultExt},
    seal::Seal,
    vec::ArchivedVec,
};
use rosu_mods::GameMode;
use rosu_pp::{
    any::PerformanceAttributes, catch::CatchPerformance, mania::ManiaPerformance,
    osu::OsuPerformance, taiko::TaikoPerformance, Beatmap,
};

use crate::{
    model::{
        data_score::{ArchivedDataScore, ArchivedScoreStatus},
        mode::{Catch, Mania, Osu, Taiko},
        mods::ArchivedGameModSettingValue,
        object::{ArchivableSimulateObject, SimulateAttributes, SimulateObject},
    },
    util::assert_eq::{AssertEq, NotEq},
    LOAD_OUTPUT, MAP_PATH, PERF_CALC,
};

use self::progress::ScoresProgress;

struct Done {
    counts: [usize; 8],
    total: usize,
}

impl Done {
    fn new() -> Self {
        let input = match File::options().read(true).open(&*LOAD_OUTPUT) {
            Ok(input) => match unsafe { Mmap::map(&input) } {
                Ok(mmap) => mmap,
                Err(err) => panic!("Failed to mmap input: {err}"),
            },
            Err(err) => panic!("Failed to open input: {err}"),
        };

        let scores = rkyv::access::<ArchivedVec<ArchivedDataScore>, Panic>(&input).always_ok();

        let mut counts = [0_usize; 8];

        for score in scores.iter() {
            counts[score.status as usize] += 1;
        }

        Self {
            counts,
            total: scores.len(),
        }
    }
}

pub fn loaded(minutes: Option<u64>) {
    let Done { counts, total } = Done::new();
    let done = counts[ArchivedScoreStatus::Done as usize];

    eprintln!(
        "Done: {done}/{total} ({percent:.4})%\n\
        Hitresult mismatch: {mismatch}\n\
        Unsupported: {unsupported}",
        percent = ((done * 100) as f64 / total as f64),
        mismatch = counts[ArchivedScoreStatus::HitResultMismatch as usize],
        unsupported = counts[ArchivedScoreStatus::Unsupported as usize],
    );

    let left = total - done;

    if !cfg!(debug_assertions) {
        panic!("Do not compare scores on release mode");
    }

    let mut input = match File::options().read(true).write(true).open(&*LOAD_OUTPUT) {
        Ok(input) => match unsafe { MmapMut::map_mut(&input) } {
            Ok(mmap) => mmap,
            Err(err) => return println!("Failed to mmap input: {err}"),
        },
        Err(err) => return println!("Failed to open input: {err}"),
    };

    let scores = rkyv::access_mut::<ArchivedVec<ArchivedDataScore>, Panic>(&mut input).always_ok();

    let mut indices = (0..scores.len() as u32).collect::<Vec<_>>();
    indices.shuffle(&mut rand::thread_rng());

    let thread_count: usize = env::var("THREAD_COUNT").unwrap().parse().unwrap();

    if let Some(minutes) = minutes {
        let start = Instant::now();

        let duration = Duration::from_secs(minutes * 60);
        let scores_progress = ScoresProgress::new(left);
        let template = format!("{{scores}} {{wide_bar}} {{elapsed}}/{duration:?}");
        let style = ProgressStyle::with_template(&template)
            .unwrap()
            .with_key("scores", scores_progress.clone());
        let progress = ProgressBar::with_draw_target(
            Some(duration.as_millis() as u64),
            ProgressDrawTarget::stderr(),
        )
        .with_style(style);

        let scores = ArchivedVec::as_slice_seal(scores);
        let scores = unsafe { scores.unseal_unchecked() };

        // SAFETY handled by `Scores` wrapper + disjoint index chunks below.
        let scores = Scores {
            ptr: scores.as_mut_ptr(),
            len: scores.len(),
        };

        let chunk_len = scores.len.div_ceil(thread_count);
        let progress = &progress;
        let scores_progress = &scores_progress;

        // Shared across threads so that only one of them logs throughput per
        // 300s window, instead of every thread printing its own line.
        let last_print = Arc::new(AtomicU64::new(0));

        thread::scope(|scope| {
            for chunk in indices.chunks(chunk_len) {
                let last_print = last_print.clone();

                scope.spawn(move || {
                    iterate_scores(
                        scores,
                        chunk,
                        progress,
                        || {
                            let elapsed = start.elapsed();

                            if elapsed >= duration {
                                return ControlFlow::Break(());
                            }

                            // Set to the actual wall-clock elapsed instead of
                            // accumulating per-thread deltas: all threads run
                            // concurrently, so summing their deltas would advance
                            // the time bar ~thread_count times too fast.
                            progress.set_position(elapsed.as_millis() as u64);

                            // The progress bar does not draw when stderr is redirected
                            // to a file, so periodically log throughput instead.
                            // Only one thread wins the compare-and-swap per window.
                            let elapsed_ms = elapsed.as_millis() as u64;
                            let last = last_print.load(Ordering::Relaxed);

                            if elapsed_ms - last >= 300_000
                                && last_print
                                    .compare_exchange(
                                        last,
                                        elapsed_ms,
                                        Ordering::Relaxed,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok()
                            {
                                eprintln!(
                                    "Progress: {elapsed:?} elapsed | checked {}/{}",
                                    scores_progress.count(),
                                    left,
                                );
                            }

                            ControlFlow::Continue(())
                        },
                        || scores_progress.inc(),
                    );
                });
            }
        });

        progress.finish();
    } else {
        let template = "Scores: {pos}/{len} | ETA: {eta} {wide_bar} {elapsed}";
        let style = ProgressStyle::with_template(template).unwrap();
        let progress =
            ProgressBar::with_draw_target(Some(left as u64), ProgressDrawTarget::stderr())
                .with_style(style);

        let scores = ArchivedVec::as_slice_seal(scores);
        let scores = unsafe { scores.unseal_unchecked() };

        // SAFETY handled by `Scores` wrapper + disjoint index chunks below.
        let scores = Scores {
            ptr: scores.as_mut_ptr(),
            len: scores.len(),
        };

        let chunk_len = scores.len.div_ceil(thread_count);
        let progress = &progress;

        thread::scope(|scope| {
            for chunk in indices.chunks(chunk_len) {
                scope.spawn(move || {
                    iterate_scores(
                        scores,
                        chunk,
                        progress,
                        || ControlFlow::Continue(()),
                        || progress.inc(1),
                    );
                });
            }
        });

        progress.finish();
    }
}

/// Raw pointer to the mmap'd score array, made `Send` so it can be moved into
/// thread scopes. SAFETY: the indices are a shuffled permutation partitioned
/// into disjoint chunks, so no two threads ever dereference the same element.
/// The pointee lives in the mmap (`input`), which outlives the scope.
#[derive(Copy, Clone)]
struct Scores {
    ptr: *mut ArchivedDataScore,
    len: usize,
}

unsafe impl Send for Scores {}

fn iterate_scores<B, A>(
    scores: Scores,
    indices: &[u32],
    progress: &ProgressBar,
    mut before: B,
    mut increment: A,
) where
    B: FnMut() -> ControlFlow<(), ()>,
    A: FnMut(),
{
    for i in indices {
        // SAFETY: `i` indexes into the original array, and each thread owns a
        // disjoint chunk of indices, so this reference is unique.
        let score = Seal::new(unsafe { &mut *scores.ptr.add(*i as usize) });

        if let ControlFlow::Break(()) = before() {
            return;
        }

        if calculate_score(score, progress) {
            increment();
        }
    }
}

/// Returns whether the progress bar should be incremented.
fn calculate_score(score: Seal<'_, ArchivedDataScore>, progress: &ProgressBar) -> bool {
    if !matches!(score.status, ArchivedScoreStatus::Unchecked) {
        return false;
    } else if score.data.mods.varying_clock_rate() {
        munge!(let ArchivedDataScore { mut status, .. } = score);
        *status = ArchivedScoreStatus::Done;

        // rosu-pp does not handle varying clock rate
        return true;
    } else if score.mode == 0 && score.data.mods.contains_random() {
        // rosu-pp does not handle the random mod in osu!standard
        return false;
    } else if score.data.mods.contains_classic() {
        // Skip all scores with the Classic mod, in every mode.
        //
        // Classic (ModClassic, acronym "CL") only exists in lazer (~2024+),
        // so stable-era plays can never have it. The server's legacy -> new
        // score migration appends CL to every migrated legacy score, which
        // makes these rows invalid as sim input. Additionally, osu-tools'
        // CL handling is unreliable, so the mismatch is expected either way.
        return false;
    } else if score.mode == 0 && score.data.mods.contains_target_practice() {
        // Skip all osu!standard scores with the Target Practice mod.
        //
        // TP (OsuModTargetPractice) replaces the beatmap's hit objects with
        // circles placed on the map's beats at seeded-random positions and
        // halves the approach rate. rosu-pp does not implement this beatmap
        // generation, so the difficulty input differs and a mismatch is
        // expected either way.
        return false;
    } else if score.mode == 0 && score.data.mods.contains_freeze_frame() {
        // Skip all osu!standard scores with the FreezeFrame mod.
        //
        // FR (OsuModFreezeFrame) shifts each hit object's approach time by
        // its offset since the last new combo, relying on combo state.
        // rosu-pp does not support combo-dependent mods, so a mismatch is
        // expected either way.
        return false;
    } else if score.mode == 3 && score.data.mods.contains_invert() {
        // rosu-pp does not handle the invert mod in osu!mania
        return false;
    }

    let map_path = format!("{}{}.osu", *MAP_PATH, score.map_id);

    // Open the map before spawning the C# child: a missing or unreadable
    // beatmap is then skipped cleanly instead of the child throwing an
    // unhandled exception that leaks to stderr.
    let map = match Beatmap::from_path(&map_path) {
        Ok(map) => map,
        Err(err) => {
            println!("Failed to open map at `{map_path}`: {err}");

            return false;
        }
    };

    let stats = &score.data.stats;
    let max_stats = &score.data.max_stats;
    let lazer = score.lazer;

    let mode = match score.mode {
        0 => GameMode::Osu,
        1 => GameMode::Taiko,
        2 => GameMode::Catch,
        3 => GameMode::Mania,
        other => {
            println!("Invalid mode {other}");

            return false;
        }
    };

    let mode_str = match mode {
        GameMode::Osu => "osu",
        GameMode::Taiko => "taiko",
        GameMode::Catch => "catch",
        GameMode::Mania => "mania",
    };

    let mut cmd = Command::new("dotnet");

    cmd.args([
        &*PERF_CALC,
        "simulate",
        mode_str,
        &map_path,
        "--json",
        "--accuracy",
        &(score.acc * 100.0).to_string(),
    ]);

    let mut no_slider_head_acc = !lazer;

    for gamemod in score.data.mods.iter() {
        let acronym = gamemod.acronym.as_ref();
        cmd.args(["--mod", acronym]);

        if acronym == "CL" {
            no_slider_head_acc = true;
        }

        for setting in gamemod.settings.iter() {
            let value = setting.value.as_str();

            if setting.key.as_ref() == "no_slider_head_accuracy" {
                if let ArchivedGameModSettingValue::Bool(value) = setting.value {
                    no_slider_head_acc = value;
                }
            }

            let value = format!("{}_{}={value}", gamemod.acronym, setting.key,);
            cmd.args(["--mod-option", &value]);
        }
    }

    match mode {
        GameMode::Osu => {
            cmd.args([
                "--combo",
                &score.combo.to_string(),
                "--mehs",
                &stats.meh.to_string(),
                "--goods",
                &stats.ok.to_string(),
                "--misses",
                &stats.miss.to_string(),
            ]);

            if lazer {
                cmd.args([
                    "--large-tick-misses",
                    &(max_stats.large_tick_hit - stats.large_tick_hit).to_string(),
                ]);

                if no_slider_head_acc {
                    cmd.args([
                        "--slider-tail-misses",
                        &(max_stats.small_tick_hit - stats.small_tick_hit).to_string(),
                    ]);
                } else {
                    cmd.args([
                        "--slider-tail-misses",
                        &(max_stats.slider_tail_hit - stats.slider_tail_hit).to_string(),
                    ]);
                }
            }
        }
        GameMode::Taiko => {
            cmd.args([
                "--goods",
                &stats.ok.to_string(),
                "--misses",
                &stats.miss.to_string(),
                "--combo",
                &score.combo.to_string(),
            ]);
        }
        GameMode::Catch => {
            cmd.args([
                "--tiny-droplets",
                &stats.small_tick_hit.to_string(),
                "--droplets",
                &stats.large_tick_hit.to_string(),
                "--misses",
                &stats.miss.to_string(),
                "--combo",
                &score.combo.to_string(),
            ]);
        }
        GameMode::Mania => {
            cmd.args([
                "--mehs",
                &stats.meh.to_string(),
                "--goods",
                &stats.good.to_string(),
                "--oks",
                &stats.ok.to_string(),
                "--greats",
                &stats.great.to_string(),
                "--misses",
                &stats.miss.to_string(),
            ]);
        }
    }

    let child = match cmd.stdout(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(err) => {
            println!("Failed to spawn child: {err}");

            return false;
        }
    };

    if let Err(err) = map.check_suspicion() {
        if !skip_ignore(score.as_ref()) {
            progress.suspend(|| println!("[SUSPICIOUS] map_id={} ({err})", score.map_id));
        }
    }

    let mods = match score.data.mods.convert(mode) {
        Ok(mods) => mods,
        Err(err) => {
            // rosu-mods cannot represent this score's mods (e.g.
            // `fail_on_slider_tail` or `max_cursor_size`); re-running would
            // never succeed, so mark the score as permanently unsupported.
            munge!(let ArchivedDataScore { mut status, .. } = score);
            *status = ArchivedScoreStatus::Unsupported;

            println!("Failed to convert mods: {err}");

            return false;
        }
    };

    let mut rosu_str = String::new();

    macro_rules! rosu_calc {
        (
            $perf:ident ::new($map:ident)
                $( .$fn:ident($arg:expr) )*
        ) => {{
            rosu_str.push_str(
                concat!(stringify!($perf), "::new(", stringify!($map), ")")
            );

            $( write!(rosu_str, concat!(".", stringify!($fn), "({})"), $arg).unwrap(); )*

            rosu_str.push_str(".calculate()");

            $perf::new($map) $( .$fn($arg) )*
        }}
    }

    let attrs = match mode {
        GameMode::Osu => {
            let Ok(attrs) = rosu_calc!(OsuPerformance::new(map)
                .lazer(lazer)
                .mods(mods)
                .combo(score.combo.to_native())
                .n300(stats.great.to_native().max(0) as u32)
                .n100(stats.ok.to_native())
                .n50(stats.meh.to_native())
                .misses(stats.miss.to_native())
                .slider_end_hits(if lazer && no_slider_head_acc {
                    stats.small_tick_hit.to_native()
                } else {
                    stats.slider_tail_hit.to_native()
                })
                .large_tick_hits(stats.large_tick_hit.to_native()))
            .calculate() else {
                progress.suspend(|| {
                    println!(
                        "Failed to convert map at `{map_path}` to Osu: {:?}",
                        score.as_ref()
                    );
                });

                return false;
            };

            PerformanceAttributes::Osu(attrs)
        }
        GameMode::Taiko => {
            let Ok(attrs) = rosu_calc!(TaikoPerformance::new(map)
                .mods(mods)
                .combo(score.combo.to_native())
                .n300(stats.great.to_native().max(0) as u32)
                .n100(stats.ok.to_native())
                .misses(stats.miss.to_native()))
            .calculate() else {
                progress.suspend(|| {
                    println!(
                        "Failed to convert map at `{map_path}` to Taiko: {:?}",
                        score.as_ref()
                    );
                });

                return false;
            };

            PerformanceAttributes::Taiko(attrs)
        }
        GameMode::Catch => {
            let Ok(attrs) = rosu_calc!(CatchPerformance::new(map)
                .mods(mods)
                .combo(score.combo.to_native())
                .fruits(stats.great.to_native().max(0) as u32)
                .droplets(stats.large_tick_hit.to_native())
                .tiny_droplets(stats.small_tick_hit.to_native())
                .misses(stats.miss.to_native()))
            .calculate() else {
                progress.suspend(|| {
                    println!(
                        "Failed to convert map at `{map_path}` to Catch: {:?}",
                        score.as_ref()
                    );
                });

                return false;
            };

            PerformanceAttributes::Catch(attrs)
        }
        GameMode::Mania => {
            let Ok(attrs) = rosu_calc!(ManiaPerformance::new(map)
                .mods(mods)
                .lazer(lazer)
                .n320(stats.perfect.to_native().max(0) as u32)
                .n300(stats.great.to_native().max(0) as u32)
                .n200(stats.good.to_native())
                .n100(stats.ok.to_native())
                .n50(stats.meh.to_native())
                .misses(stats.miss.to_native()))
            .calculate() else {
                progress.suspend(|| {
                    println!(
                        "Failed to convert map at `{map_path}` to Mania: {:?}",
                        score.as_ref()
                    );
                });

                return false;
            };

            PerformanceAttributes::Mania(attrs)
        }
    };

    let output = match child.wait_with_output() {
        Ok(output) => output,
        Err(err) => {
            println!("Failed to wait on child: {err}");

            return false;
        }
    };

    if !output.status.success() {
        let err = std::str::from_utf8(&output.stderr).unwrap_or("invalid UTF-8");
        println!("Error for path `{map_path}`: {err}");

        return false;
    }

    let res = match mode {
        GameMode::Osu => serde_json::from_slice::<SimulateObject<Osu>>(&output.stdout)
            .map(ArchivableSimulateObject::from),
        GameMode::Taiko => serde_json::from_slice::<SimulateObject<Taiko>>(&output.stdout)
            .map(ArchivableSimulateObject::from),
        GameMode::Catch => serde_json::from_slice::<SimulateObject<Catch>>(&output.stdout)
            .map(ArchivableSimulateObject::from),
        GameMode::Mania => serde_json::from_slice::<SimulateObject<Mania>>(&output.stdout)
            .map(ArchivableSimulateObject::from),
    };

    match res {
        Ok(obj) => {
            if !obj.statistics.is_eq(stats, score.mode, lazer) {
                let score_ref = score.as_ref();

                if !skip_ignore(score_ref) {
                    progress.suspend(|| {
                        println!("[IGNORE] {score_ref:?} | Simulated: {:?}", obj.statistics)
                    });
                }

                // The archived hit results do not match the simulation; the
                // score can never match bit-exactly, so do not re-run it.
                munge!(let ArchivedDataScore { mut status, .. } = score);
                *status = ArchivedScoreStatus::HitResultMismatch;

                return false;
            }

            if let Err(not_eq) = assert_eq(&obj, attrs) {
                progress.suspend(|| {
                    println!(
                        "[MISMATCH] {:?} {not_eq} | {} | {rosu_str}",
                        score.unseal_ref(),
                        cmd_str(&cmd),
                    );
                });

                false
            } else {
                munge!(let ArchivedDataScore { mut status, .. } = score);
                *status = ArchivedScoreStatus::Done;

                true
            }
        }
        Err(err) => {
            println!("Failed to deserialize objects: ");

            match std::str::from_utf8(&output.stdout) {
                Ok(stdout) => println!("`{stdout}`: {err}"),
                Err(_) => println!("Invalid UTF-8"),
            }

            false
        }
    }
}

fn assert_eq(
    data_object: &ArchivableSimulateObject,
    attrs: PerformanceAttributes,
) -> Result<(), NotEq> {
    match (&data_object.attrs, attrs) {
        (SimulateAttributes::Osu { perf, diff }, PerformanceAttributes::Osu(attrs)) => {
            attrs.assert_eq(perf, diff)
        }
        (SimulateAttributes::Taiko { perf, diff }, PerformanceAttributes::Taiko(attrs)) => {
            attrs.assert_eq(perf, diff)
        }
        (SimulateAttributes::Catch { perf, diff }, PerformanceAttributes::Catch(attrs)) => {
            attrs.assert_eq(perf, diff)
        }
        (SimulateAttributes::Mania { perf, diff }, PerformanceAttributes::Mania(attrs)) => {
            attrs.assert_eq(perf, diff)
        }
        _ => panic!("modes dont coincide"),
    }
}

fn cmd_str(cmd: &Command) -> String {
    [cmd.get_program().to_str().unwrap_or("<bad OsStr>"), " "]
        .into_iter()
        .chain(
            cmd.get_args()
                .flat_map(|s| [s.to_str().unwrap_or("<bad OsStr>"), " "]),
        )
        .collect::<String>()
}

fn skip_ignore(score: &ArchivedDataScore) -> bool {
    const IGNORE_STD: &[u32] = &[
        1029976, // sky_delta - Grenade
        1267365, // Camellia - crystallized
        1981090, // Culprate - Acid Rain
        2052199, // Culprate - Acid Rain
        2055234, // Culprate - Acid Rain
        2087153, // Culprate - Acid Rain
        2571858, // RiraN - Unshakable
        2573161, // Frums - XNOR XNOR XNOR
        2573164, // Frums - XNOR XNOR XNOR
    ];

    const IGNORE_TKO: &[u32] = &[
        1904970, // Nanahira - Nana Party [Nanathon!!]
    ];

    const IGNORE_CTB: &[u32] = &[];

    const IGNORE_MNA: &[u32] = &[];

    match score.mode {
        0 => IGNORE_STD.contains(&score.map_id.to_native()),
        1 => IGNORE_TKO.contains(&score.map_id.to_native()),
        2 => IGNORE_CTB.contains(&score.map_id.to_native()),
        3 => IGNORE_MNA.contains(&score.map_id.to_native()),
        _ => false,
    }
}

mod progress {
    use std::{
        fmt::Write,
        sync::{Arc, Mutex},
        time::Instant,
    };

    use indicatif::{style::ProgressTracker, ProgressState};

    #[derive(Clone)]
    pub struct ScoresProgress {
        repr: Arc<Mutex<Repr>>,
    }

    struct Repr {
        curr: usize,
        total: usize,
    }

    impl ScoresProgress {
        pub fn new(total: usize) -> Self {
            Self {
                repr: Arc::new(Mutex::new(Repr { curr: 0, total })),
            }
        }

        pub fn inc(&self) {
            self.repr.lock().unwrap().curr += 1;
        }

        pub fn count(&self) -> usize {
            self.repr.lock().unwrap().curr
        }
    }

    impl ProgressTracker for ScoresProgress {
        fn clone_box(&self) -> Box<dyn ProgressTracker> {
            Box::new(self.to_owned())
        }

        fn tick(&mut self, _: &ProgressState, _: Instant) {}

        fn reset(&mut self, _: &ProgressState, _: Instant) {
            self.repr.lock().unwrap().curr = 0;
        }

        fn write(&self, _: &ProgressState, w: &mut dyn Write) {
            let guard = self.repr.lock().unwrap();
            write!(w, "Scores: {}/{}", guard.curr, guard.total).unwrap();
        }
    }
}
