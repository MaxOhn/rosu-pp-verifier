# rosu-pp-verifier

Binary with various subcommands to compare the difficulty & performance calculation outputs of osu!lazer with rosu-pp. It shells out to the C# `PerformanceCalculator` of [osu-tools](https://github.com/ppy/osu-tools) for every score or map, runs the equivalent rosu-pp calculation, and compares all fields bit-exactly (via `to_bits()` equality, no tolerance).

There are two workflows:

1. **Archived scores**: Load real scores from [data.ppy.sh](https://data.ppy.sh/) dumps and compare them against rosu-pp (the `load` + `loaded` subcommands).
2. **Simulated maps**: Let osu!lazer calculate attributes for beatmap files and compare them against rosu-pp (the `calculate` + `compare` subcommands).

# Prerequisites

- Rust toolchain (2021 edition or newer)
- .NET SDK 8 (the verifier invokes `dotnet` with `PerformanceCalculator.dll`)
- Local clones of the following repositories, checked out side by side with this one:
  - [`rosu-pp`](https://github.com/MaxOhn/rosu-pp) - the crate under test, expected at `../rosu-pp`
  - [`osu`](https://github.com/ppy/osu)
  - [`osu-tools`](https://github.com/ppy/osu-tools)
- Build `PerformanceCalculator` from osu-tools in Release mode (`dotnet build -c Release` in `osu-tools/PerformanceCalculator`). Make sure osu-tools' `PerformanceCalculator` references your local `osu` checkout (the repo has a plumbing commit for this). Pin both repositories to the osu!/osu-tools versions you want to verify against - ideally the same commits that rosu-pp's reference gates are pinned to.

# Configuration

The binary loads environment variables from a `.env` file in the repository root via `dotenvy` at startup. Copy the provided example and fill in the paths:

```
cp .env.example .env
```

| Variable | Meaning |
| --- | --- |
| `MAP_PATH` | Directory containing `.osu` beatmap files, named `<map_id>.osu` |
| `PERF_CALC` | Path to `PerformanceCalculator.dll` |
| `SIMULATE_OUTPUT` | Where `calculate` serializes its rkyv output (can stay as-is) |
| `LOAD_OUTPUT` | Where `load` serializes its rkyv output (can stay as-is) |
| `THREAD_COUNT` | Number of threads for the comparison runs. Higher counts do help throughput in practice, but do not necessarily increase performance |
| `SCORES_SQL_OSU` | Path to `scores.sql` with osu!std scores |
| `SCORES_SQL_TAIKO` | Path to `scores.sql` with osu!taiko scores |
| `SCORES_SQL_CATCH` | Path to `scores.sql` with osu!catch scores |
| `SCORES_SQL_MANIA` | Path to `scores.sql` with osu!mania scores |

# Workflow: Archived scores from data.ppy.sh

1. Download score dumps for a mode, e.g. `2025_11_01_performance_mania_random_10000.tar.bz2`.
2. Extract the file. Only the `scores.sql` file is needed.
3. Ensure you have all required beatmaps. If you are unsure, download and extract the corresponding `osu_files.tar.bz2` file into your beatmaps directory (`MAP_PATH`).
4. Load the scores: `cargo run --release -- load [--mode <MODE>]`. `--mode` accepts `0` (osu), `1` (taiko), `2` (catch), `3` (mania); omit it to load all four. The scores are parsed from the `scores.sql` INSERT statements and serialized to `LOAD_OUTPUT`.
5. Compare them against rosu-pp: `cargo run -- loaded [--minutes <MINUTES>]`. `--minutes` bounds the run to a fixed amount of time; without it, the run sweeps every loaded score.

Notes:

- `loaded` must be run as a **debug** build - it panics in release builds. The same applies to `compare` and `recalculate`.
- The run is **resumable**: every score gets a persisted status (`Unchecked`, `Done`, `HitResultMismatch`, `Unsupported`) in the rkyv archive, and subsequent runs only check the `Unchecked` ones. A summary of these counts is printed on stderr at startup.
- The following scores are skipped automatically, since the archived score can not be reproduced faithfully:
  - scores with varying clock rates
  - osu!std Random mod (unreliable replay input)
  - Classic mod (all modes, legacy-migrated rows)
  - Target Practice and FreezeFrame (osu!std), Invert (mania)
  - scores whose beatmap is missing from `MAP_PATH` (a message is printed)
  - scores whose mods `rosu-mods` can not represent (marked `Unsupported`)
- Mismatches are printed on stdout as `[MISMATCH]` lines naming the field and showing the rosu-pp vs osu-tools value. The score then gets marked `HitResultMismatch`.
- A small list of maps with known, deliberately ignored mismatches lives in `skip_ignore` in `src/commands/loaded.rs`.

# Workflow: Simulated maps

This workflow verifies raw beatmap difficulty calculation without any score attached.

1. Put `.osu` files named `<map_id>.osu` into your beatmaps directory (`MAP_PATH`).
2. Run `cargo run --release -- calculate [--overwrite]`. For each map, this invokes `dotnet <PERF_CALC> simulate <mode> <path> --json --mod <mod>` for a fixed mod list per mode - osu!std maps are also simulated in all four modes as converts - and serializes the results to `SIMULATE_OUTPUT`.
3. Run `cargo run -- compare` (debug build only). This recalculates the attributes with rosu-pp and asserts bit-equality against the stored osu-tools values.

`recalculate` exists as a third helper: it re-runs osu-tools for the map IDs listed in `RECALC_MAP_IDS` and patches `SIMULATE_OUTPUT` in place. It is only useful when the osu!lazer/osu-tools checkout used to generate the output changed.