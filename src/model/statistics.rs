use std::fmt;

#[derive(Default, serde::Deserialize, rkyv::Archive, rkyv::Serialize)]
#[serde(default)]
#[rkyv(compare(PartialEq))]
pub struct Statistics {
    // Signed: osu-tools computes a negative value here when a score's hit
    // counts exceed the beatmap maximum (e.g. Classic-mod mania scores). Such
    // scores are impossible and are ignored, since the is_eq comparison then
    // fails on this field.
    pub perfect: i32,
    // Signed: osu-tools computes a negative value here when a score's hit
    // counts exceed the beatmap maximum (e.g. anomalous catch scores with more
    // misses than max combo). Such scores are impossible and are ignored, since
    // the is_eq comparison then fails on this field.
    pub great: i32,
    pub good: u32,
    pub ok: u32,
    pub meh: u32,
    pub miss: u32,
    pub large_tick_hit: u32,
    pub small_tick_hit: u32,
    pub slider_tail_hit: u32,
    // Signed: osu-tools computes a negative value here when a score's tiny
    // droplet count exceeds the beatmap maximum. Such scores are impossible
    // and are ignored, since the is_eq comparison then fails on this field.
    pub small_tick_miss: i32,
}

impl Statistics {
    pub fn is_eq(&self, other: &ArchivedStatistics, mode: u8, lazer: bool) -> bool {
        if mode == 0 {
            // The osu simulate output only contains great/ok/meh/miss
            // (plus slider_tail_hit for lazer scores). Large tick hits are
            // passed as misses instead, so they can not be compared here.
            self.great == other.great
                && self.ok == other.ok
                && self.meh == other.meh
                && self.miss == other.miss
                && (!lazer || self.slider_tail_hit == other.slider_tail_hit)
        } else {
            self == other
        }
    }
}

impl fmt::Debug for Statistics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            perfect,
            great,
            good,
            ok,
            meh,
            miss,
            large_tick_hit,
            small_tick_hit,
            slider_tail_hit,
            small_tick_miss,
        } = self;

        let mut debug = f.debug_struct("Statistics");

        if *perfect != 0 {
            debug.field("perfect", perfect);
        }

        if *great != 0 {
            debug.field("great", great);
        }

        if *good > 0 {
            debug.field("good", good);
        }

        if *ok > 0 {
            debug.field("ok", ok);
        }

        if *meh > 0 {
            debug.field("meh", meh);
        }

        if *miss > 0 {
            debug.field("miss", miss);
        }

        if *large_tick_hit > 0 {
            debug.field("large_tick_hit", large_tick_hit);
        }

        if *small_tick_hit > 0 {
            debug.field("small_tick_hit", small_tick_hit);
        }

        if *small_tick_miss != 0 {
            debug.field("small_tick_miss", small_tick_miss);
        }

        if *slider_tail_hit > 0 {
            debug.field("slider_tail_hit", slider_tail_hit);
        }

        debug.finish()
    }
}

impl fmt::Debug for ArchivedStatistics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            perfect,
            great,
            good,
            ok,
            meh,
            miss,
            large_tick_hit,
            small_tick_hit,
            slider_tail_hit,
            small_tick_miss,
        } = self;

        let mut debug = f.debug_struct("Statistics");

        if *perfect > 0 {
            debug.field("perfect", perfect);
        }

        if *great > 0 {
            debug.field("great", great);
        }

        if *good > 0 {
            debug.field("good", good);
        }

        if *ok > 0 {
            debug.field("ok", ok);
        }

        if *meh > 0 {
            debug.field("meh", meh);
        }

        if *miss > 0 {
            debug.field("miss", miss);
        }

        if *large_tick_hit > 0 {
            debug.field("large_tick_hit", large_tick_hit);
        }

        if *small_tick_hit > 0 {
            debug.field("small_tick_hit", small_tick_hit);
        }

        if *small_tick_miss != 0 {
            debug.field("small_tick_miss", small_tick_miss);
        }

        if *slider_tail_hit > 0 {
            debug.field("slider_tail_hit", slider_tail_hit);
        }

        debug.finish()
    }
}
