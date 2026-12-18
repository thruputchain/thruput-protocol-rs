//! Arithmetic on `TimePoint`, `TimeSpan` and `BlockHeight`, their conversions
//! to and from plain numbers, and the `Debug` forms of the two time types.
//! The rules are documented, with an example, in `docs/types.md`, which
//! renders as the `types` module documentation; this module is private.
//!
//! This module is the only code that sees the integer inside any of the
//! three, and it reaches it through `new` and `into_inner` alone.

use core::fmt;
use core::ops::{
    Add, AddAssign, Div, DivAssign, Mul, MulAssign, Rem, RemAssign, Sub,
    SubAssign,
};
use core::time::Duration;

use crate::types::{BlockHeight, TimePoint, TimeSpan};

/// A [`TimePoint`] and a [`TimeSpan`] count in nanoseconds.
const NANOS_PER_SEC: u64 = 1_000_000_000;

/// The span of `count` of a unit that is `nanos_each` nanoseconds long.
const fn span_of(count: u64, nanos_each: u64) -> TimeSpan {
    match count.checked_mul(nanos_each) {
        Some(nanos) => TimeSpan::new(nanos),
        None => panic!("overflow in TimeSpan constructor"),
    }
}

impl TimeSpan {
    /// No time at all.
    pub const ZERO: TimeSpan = TimeSpan::new(0);

    /// The longest span there is: about 584 years.
    pub const MAX: TimeSpan = TimeSpan::new(u64::MAX);

    /// A span of `nanos` nanoseconds.
    pub const fn from_nanos(nanos: u64) -> TimeSpan {
        TimeSpan::new(nanos)
    }

    /// A span of `micros` microseconds. Panics on overflow.
    pub const fn from_micros(micros: u64) -> TimeSpan {
        span_of(micros, 1_000)
    }

    /// A span of `millis` milliseconds. Panics on overflow.
    pub const fn from_millis(millis: u64) -> TimeSpan {
        span_of(millis, 1_000_000)
    }

    /// A span of `secs` seconds. Panics on overflow.
    pub const fn from_secs(secs: u64) -> TimeSpan {
        span_of(secs, NANOS_PER_SEC)
    }

    /// A span of `mins` minutes. Panics on overflow.
    pub const fn from_mins(mins: u64) -> TimeSpan {
        span_of(mins, 60 * NANOS_PER_SEC)
    }

    /// A span of `hours` hours. Panics on overflow.
    pub const fn from_hours(hours: u64) -> TimeSpan {
        span_of(hours, 3_600 * NANOS_PER_SEC)
    }

    /// A span of `days` 24-hour days. Panics on overflow.
    pub const fn from_days(days: u64) -> TimeSpan {
        span_of(days, 86_400 * NANOS_PER_SEC)
    }

    /// The span as long as `duration`, or `None` if it is too long to
    /// represent. A span converts back with `Duration::from`.
    pub const fn from_duration(duration: Duration) -> Option<TimeSpan> {
        let nanos = duration.as_nanos();
        if nanos > u64::MAX as u128 {
            None
        } else {
            Some(TimeSpan::new(nanos as u64))
        }
    }

    /// The whole seconds in the span.
    pub fn as_secs(self) -> u64 {
        self.into_inner() / NANOS_PER_SEC
    }

    /// The whole milliseconds in the span.
    pub fn as_millis(self) -> u128 {
        (self.into_inner() / 1_000_000) as u128
    }

    /// The whole microseconds in the span.
    pub fn as_micros(self) -> u128 {
        (self.into_inner() / 1_000) as u128
    }

    /// The nanoseconds in the span.
    pub fn as_nanos(self) -> u128 {
        self.into_inner() as u128
    }

    /// `self + other`, or `None` on overflow.
    pub fn checked_add(self, other: TimeSpan) -> Option<TimeSpan> {
        self.into_inner()
            .checked_add(other.into_inner())
            .map(TimeSpan::new)
    }

    /// `self - other`, or `None` if `other` is the longer.
    pub fn checked_sub(self, other: TimeSpan) -> Option<TimeSpan> {
        self.into_inner()
            .checked_sub(other.into_inner())
            .map(TimeSpan::new)
    }

    /// `self * count`, or `None` on overflow.
    pub fn checked_mul(self, count: u64) -> Option<TimeSpan> {
        self.into_inner().checked_mul(count).map(TimeSpan::new)
    }

    /// `self / count`, rounded down, or `None` if `count` is zero.
    pub fn checked_div(self, count: u64) -> Option<TimeSpan> {
        self.into_inner().checked_div(count).map(TimeSpan::new)
    }

    /// How many whole `period`s fit in the span, and the time left over, or
    /// `None` if `period` is [`TimeSpan::ZERO`].
    ///
    /// For which period of a schedule a moment falls in, and how far into
    /// it:
    ///
    /// ```
    /// use thruput_xdr::types::TimeSpan;
    ///
    /// let elapsed = TimeSpan::from_hours(50);
    /// let (days, into_day) =
    ///     elapsed.checked_div_rem(TimeSpan::from_days(1)).unwrap();
    /// assert_eq!((days, into_day), (2, TimeSpan::from_hours(2)));
    /// ```
    ///
    /// `self / period` and `self % period` are the two halves, and panic
    /// when `period` is zero.
    pub fn checked_div_rem(self, period: TimeSpan) -> Option<(u64, TimeSpan)> {
        let (nanos, period) = (self.into_inner(), period.into_inner());
        Some((
            nanos.checked_div(period)?,
            TimeSpan::new(nanos.checked_rem(period)?),
        ))
    }
}

impl From<TimeSpan> for Duration {
    fn from(span: TimeSpan) -> Duration {
        Duration::from_nanos(span.into_inner())
    }
}

impl TimePoint {
    /// The Unix epoch, 1970-01-01T00:00:00Z: the timepoint every other one
    /// is counted from.
    ///
    /// `TimePoint::UNIX_EPOCH + TimeSpan::from_secs(secs)` builds a timepoint
    /// from a Unix seconds value, and
    /// `t.duration_since(TimePoint::UNIX_EPOCH)` reads one back.
    pub const UNIX_EPOCH: TimePoint = TimePoint::new(0);

    /// The latest timepoint there is, in the year 2554.
    ///
    /// The value for "never": a deadline that no block time reaches, or an
    /// expiry that is not set. [`saturating_add`](Self::saturating_add)
    /// stops here.
    pub const MAX: TimePoint = TimePoint::new(u64::MAX);

    /// `self + span`, or `None` if that is past the end of the
    /// representable range.
    pub fn checked_add(self, span: TimeSpan) -> Option<TimePoint> {
        self.into_inner()
            .checked_add(span.into_inner())
            .map(TimePoint::new)
    }

    /// `self - span`, or `None` if that is before the Unix epoch.
    pub fn checked_sub(self, span: TimeSpan) -> Option<TimePoint> {
        self.into_inner()
            .checked_sub(span.into_inner())
            .map(TimePoint::new)
    }

    /// `self + span`, or [`TimePoint::MAX`] if that overflows.
    ///
    /// The natural form for a deadline that a caller-supplied span may push
    /// past the end of the range: the result then simply reads as "never".
    pub fn saturating_add(self, span: TimeSpan) -> TimePoint {
        TimePoint::new(self.into_inner().saturating_add(span.into_inner()))
    }

    /// `self - span`, or [`TimePoint::UNIX_EPOCH`] if that would precede it.
    pub fn saturating_sub(self, span: TimeSpan) -> TimePoint {
        TimePoint::new(self.into_inner().saturating_sub(span.into_inner()))
    }

    /// The time from `earlier` to `self`, or [`TimeSpan::ZERO`] if `earlier`
    /// is in fact later: for the time left before a deadline, say, which is
    /// none once it has passed.
    ///
    /// `self - earlier` panics instead when `earlier` is later, and
    /// [`checked_duration_since`](Self::checked_duration_since) returns
    /// `None`.
    pub fn duration_since(self, earlier: TimePoint) -> TimeSpan {
        TimeSpan::new(self.into_inner().saturating_sub(earlier.into_inner()))
    }

    /// The time from `earlier` to `self`, or `None` if `earlier` is in fact
    /// later.
    pub fn checked_duration_since(
        self,
        earlier: TimePoint,
    ) -> Option<TimeSpan> {
        self.into_inner()
            .checked_sub(earlier.into_inner())
            .map(TimeSpan::new)
    }
}

/// Conversions to and from a plain number, which name what it counts.
impl TimePoint {
    /// The timepoint `nanos` nanoseconds after the Unix epoch.
    pub const fn from_unix_nanos(nanos: u64) -> TimePoint {
        TimePoint::new(nanos)
    }

    /// The nanoseconds from the Unix epoch to the timepoint.
    pub fn as_unix_nanos(self) -> u64 {
        self.into_inner()
    }
}

// TimePoint and TimeSpan carry `#[rust(no_debug)]` in types.x: a derived
// Debug would print the bare count of the unit, `TimePoint { inner:
// 1700000000000000000 }`. Types that hold them inherit these forms through
// their derived Debug implementations.

impl fmt::Debug for TimeSpan {
    /// The span as [`Duration`] prints it: `TimeSpan(1.5s)`. A precision
    /// applies as it does to a `Duration`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TimeSpan")
            .field(&Duration::from(*self))
            .finish()
    }
}

impl fmt::Debug for TimePoint {
    /// The timepoint as an RFC 3339 UTC timestamp:
    /// `TimePoint(2023-11-14T22:13:20.5Z)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TimePoint").field(&Rfc3339(*self)).finish()
    }
}

/// Formats a timepoint as an RFC 3339 UTC timestamp, with the fraction of a
/// second only when it is not zero, and then without trailing zeros. Every
/// representable timepoint falls in years 1970 to 2554, so the year always
/// has four digits.
struct Rfc3339(TimePoint);

impl fmt::Debug for Rfc3339 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let since_epoch =
            Duration::from(self.0.duration_since(TimePoint::UNIX_EPOCH));
        let secs = since_epoch.as_secs();
        let (year, month, day) = civil_from_days(secs / 86_400);
        let secs_of_day = secs % 86_400;
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            secs_of_day / 3_600,
            secs_of_day / 60 % 60,
            secs_of_day % 60,
        )?;
        let mut fraction = since_epoch.subsec_nanos();
        if fraction != 0 {
            let mut digits = 9;
            while fraction % 10 == 0 {
                fraction /= 10;
                digits -= 1;
            }
            write!(f, ".{fraction:0digits$}")?;
        }
        f.write_str("Z")
    }
}

/// The Gregorian `(year, month, day)` that is `days` days after 1970-01-01.
///
/// Howard Hinnant's `civil_from_days`
/// (<https://howardhinnant.github.io/date_algorithms.html#civil_from_days>),
/// in unsigned arithmetic since no timepoint precedes the epoch. It counts
/// from 0000-03-01, so that a leap day falls at the end of its year and of
/// its 400-year era.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524
        - day_of_era / 146_096)
        / 365;
    let day_of_year =
        day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // Months counted from March.
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    (year, month, day)
}

// The operators. Each by-value impl holds the logic; the forms that take a
// reference forward to it.

impl Add<TimeSpan> for TimePoint {
    type Output = TimePoint;

    fn add(self, rhs: TimeSpan) -> TimePoint {
        self.checked_add(rhs)
            .expect("overflow when adding time span to timepoint")
    }
}

impl Add<TimeSpan> for &TimePoint {
    type Output = TimePoint;

    fn add(self, rhs: TimeSpan) -> TimePoint {
        *self + rhs
    }
}

impl AddAssign<TimeSpan> for TimePoint {
    fn add_assign(&mut self, rhs: TimeSpan) {
        *self = *self + rhs;
    }
}

impl Sub<TimeSpan> for TimePoint {
    type Output = TimePoint;

    fn sub(self, rhs: TimeSpan) -> TimePoint {
        self.checked_sub(rhs)
            .expect("overflow when subtracting time span from timepoint")
    }
}

impl Sub<TimeSpan> for &TimePoint {
    type Output = TimePoint;

    fn sub(self, rhs: TimeSpan) -> TimePoint {
        *self - rhs
    }
}

impl SubAssign<TimeSpan> for TimePoint {
    fn sub_assign(&mut self, rhs: TimeSpan) {
        *self = *self - rhs;
    }
}

impl Sub<TimePoint> for TimePoint {
    type Output = TimeSpan;

    fn sub(self, rhs: TimePoint) -> TimeSpan {
        self.checked_duration_since(rhs)
            .expect("overflow when subtracting timepoints")
    }
}

impl Sub<&TimePoint> for TimePoint {
    type Output = TimeSpan;

    fn sub(self, rhs: &TimePoint) -> TimeSpan {
        self - *rhs
    }
}

impl Sub<TimePoint> for &TimePoint {
    type Output = TimeSpan;

    fn sub(self, rhs: TimePoint) -> TimeSpan {
        *self - rhs
    }
}

impl Sub<&TimePoint> for &TimePoint {
    type Output = TimeSpan;

    fn sub(self, rhs: &TimePoint) -> TimeSpan {
        *self - *rhs
    }
}

impl Add for TimeSpan {
    type Output = TimeSpan;

    fn add(self, rhs: TimeSpan) -> TimeSpan {
        self.checked_add(rhs)
            .expect("overflow when adding time spans")
    }
}

impl AddAssign for TimeSpan {
    fn add_assign(&mut self, rhs: TimeSpan) {
        *self = *self + rhs;
    }
}

impl Sub for TimeSpan {
    type Output = TimeSpan;

    fn sub(self, rhs: TimeSpan) -> TimeSpan {
        self.checked_sub(rhs)
            .expect("overflow when subtracting time spans")
    }
}

impl SubAssign for TimeSpan {
    fn sub_assign(&mut self, rhs: TimeSpan) {
        *self = *self - rhs;
    }
}

impl Mul<u64> for TimeSpan {
    type Output = TimeSpan;

    fn mul(self, rhs: u64) -> TimeSpan {
        self.checked_mul(rhs)
            .expect("overflow when multiplying time span")
    }
}

impl Mul<TimeSpan> for u64 {
    type Output = TimeSpan;

    fn mul(self, rhs: TimeSpan) -> TimeSpan {
        rhs * self
    }
}

impl MulAssign<u64> for TimeSpan {
    fn mul_assign(&mut self, rhs: u64) {
        *self = *self * rhs;
    }
}

impl Div<u64> for TimeSpan {
    type Output = TimeSpan;

    fn div(self, rhs: u64) -> TimeSpan {
        self.checked_div(rhs)
            .expect("division of time span by zero")
    }
}

impl DivAssign<u64> for TimeSpan {
    fn div_assign(&mut self, rhs: u64) {
        *self = *self / rhs;
    }
}

/// How many whole `rhs` fit in the span.
impl Div for TimeSpan {
    type Output = u64;

    fn div(self, rhs: TimeSpan) -> u64 {
        match self.checked_div_rem(rhs) {
            Some((count, _)) => count,
            None => panic!("division of time span by zero time span"),
        }
    }
}

/// The time left over after the whole `rhs` that fit in the span.
impl Rem for TimeSpan {
    type Output = TimeSpan;

    fn rem(self, rhs: TimeSpan) -> TimeSpan {
        match self.checked_div_rem(rhs) {
            Some((_, rest)) => rest,
            None => panic!("remainder of time span by zero time span"),
        }
    }
}

impl RemAssign for TimeSpan {
    fn rem_assign(&mut self, rhs: TimeSpan) {
        *self = *self % rhs;
    }
}

impl BlockHeight {
    /// The height of the chain's first block.
    pub const ZERO: BlockHeight = BlockHeight::new(0);

    /// The greatest height there is: one that no chain reaches, for an
    /// expiry that is not set.
    pub const MAX: BlockHeight = BlockHeight::new(i64::MAX);

    /// `self + blocks`, or `None` on overflow.
    pub fn checked_add(self, blocks: i64) -> Option<BlockHeight> {
        self.into_inner().checked_add(blocks).map(BlockHeight::new)
    }

    /// `self - blocks`, or `None` on overflow.
    pub fn checked_sub(self, blocks: i64) -> Option<BlockHeight> {
        self.into_inner().checked_sub(blocks).map(BlockHeight::new)
    }

    /// The height after this one.
    ///
    /// For a height of one's own chain, which never reaches [`MAX`](Self::MAX):
    /// panics there. Compare a height someone else chose with
    /// [`follows`](Self::follows), which cannot fail.
    pub fn after(self) -> BlockHeight {
        match self.checked_add(1) {
            Some(height) => height,
            None => panic!("no block height follows the highest"),
        }
    }

    /// The height before this one. Panics at the lowest height; see
    /// [`after`](Self::after).
    pub fn before(self) -> BlockHeight {
        match self.checked_sub(1) {
            Some(height) => height,
            None => panic!("no block height precedes the lowest"),
        }
    }

    /// Whether this is the height right after `parent`. Never panics.
    pub fn follows(self, parent: BlockHeight) -> bool {
        parent.checked_add(1) == Some(self)
    }

    /// The heights from this one up to, not including, `end`, in order: none
    /// if `end` is not above this height. Never panics.
    pub fn until(self, end: BlockHeight) -> impl Iterator<Item = BlockHeight> {
        (self.into_inner()..end.into_inner()).map(BlockHeight::new)
    }

    /// The height as an unsigned number, or `None` for a negative height,
    /// which no block has.
    pub fn to_u64(self) -> Option<u64> {
        u64::try_from(self.into_inner()).ok()
    }

    /// The blocks from `earlier` to `self`: negative if `earlier` is in fact
    /// later.
    ///
    /// The same as `self - earlier`. Panics if the difference overflows
    /// `i64`; see [`checked_blocks_since`](Self::checked_blocks_since).
    pub fn blocks_since(self, earlier: BlockHeight) -> i64 {
        match self.checked_blocks_since(earlier) {
            Some(blocks) => blocks,
            None => panic!("overflow when subtracting block heights"),
        }
    }

    /// The blocks from `earlier` to `self`, or `None` if the difference
    /// overflows `i64`.
    pub fn checked_blocks_since(self, earlier: BlockHeight) -> Option<i64> {
        self.into_inner().checked_sub(earlier.into_inner())
    }
}

/// Conversions to and from a plain number, which name what it counts.
impl BlockHeight {
    /// The height of the block that `blocks` blocks precede.
    pub const fn from_blocks(blocks: i64) -> BlockHeight {
        BlockHeight::new(blocks)
    }

    /// The number of blocks that precede the block at this height.
    pub fn as_blocks(self) -> i64 {
        self.into_inner()
    }
}

/// The height as its number of blocks: `1000`.
///
/// Behind `std`, as the `Display` impls of the generated enums are, so that
/// a contract does not pull in formatting code by printing a height.
#[cfg(feature = "std")]
impl fmt::Display for BlockHeight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.into_inner(), f)
    }
}

impl Add<i64> for BlockHeight {
    type Output = BlockHeight;

    fn add(self, rhs: i64) -> BlockHeight {
        self.checked_add(rhs)
            .expect("overflow when adding blocks to height")
    }
}

impl Add<i64> for &BlockHeight {
    type Output = BlockHeight;

    fn add(self, rhs: i64) -> BlockHeight {
        *self + rhs
    }
}

impl AddAssign<i64> for BlockHeight {
    fn add_assign(&mut self, rhs: i64) {
        *self = *self + rhs;
    }
}

impl Sub<i64> for BlockHeight {
    type Output = BlockHeight;

    fn sub(self, rhs: i64) -> BlockHeight {
        self.checked_sub(rhs)
            .expect("overflow when subtracting blocks from height")
    }
}

impl Sub<i64> for &BlockHeight {
    type Output = BlockHeight;

    fn sub(self, rhs: i64) -> BlockHeight {
        *self - rhs
    }
}

impl SubAssign<i64> for BlockHeight {
    fn sub_assign(&mut self, rhs: i64) {
        *self = *self - rhs;
    }
}

impl Sub<BlockHeight> for BlockHeight {
    type Output = i64;

    fn sub(self, rhs: BlockHeight) -> i64 {
        self.blocks_since(rhs)
    }
}

impl Sub<&BlockHeight> for BlockHeight {
    type Output = i64;

    fn sub(self, rhs: &BlockHeight) -> i64 {
        self - *rhs
    }
}

impl Sub<BlockHeight> for &BlockHeight {
    type Output = i64;

    fn sub(self, rhs: BlockHeight) -> i64 {
        *self - rhs
    }
}

impl Sub<&BlockHeight> for &BlockHeight {
    type Output = i64;

    fn sub(self, rhs: &BlockHeight) -> i64 {
        *self - *rhs
    }
}

#[cfg(test)]
// The operators on references are part of what is tested.
#[allow(clippy::op_ref)]
mod tests {
    use super::*;

    const DAY: TimeSpan = TimeSpan::from_days(1);
    /// The shortest span that is not zero, whatever the unit.
    const TICK: TimeSpan = TimeSpan::new(1);
    const LONGEST: TimeSpan = TimeSpan::MAX;

    /// The timepoint `ticks` of the unit after the epoch.
    fn timepoint(ticks: u64) -> TimePoint {
        TimePoint::new(ticks)
    }

    fn height(blocks: i64) -> BlockHeight {
        BlockHeight::from_blocks(blocks)
    }

    #[test]
    fn timepoints_spans_and_heights_are_copy() {
        #[derive(Clone, Copy)]
        struct Terms {
            end: TimePoint,
            period: TimeSpan,
            expiry: BlockHeight,
        }

        let terms = Terms {
            end: timepoint(1_000),
            period: DAY,
            expiry: height(10),
        };
        let copy = terms;
        // Operands by value, and still usable afterwards.
        assert_eq!(terms.end + terms.period - copy.period, copy.end);
        assert_eq!(terms.end - copy.end, TimeSpan::ZERO);
        assert_eq!(terms.expiry + 1 - copy.expiry, 1);
        assert_eq!(terms.expiry, copy.expiry);
    }

    #[test]
    fn spans_build_from_units() {
        assert_eq!(TimeSpan::from_secs(60), TimeSpan::from_mins(1));
        assert_eq!(TimeSpan::from_mins(60), TimeSpan::from_hours(1));
        assert_eq!(TimeSpan::from_hours(24), DAY);
        assert_eq!(DAY.as_secs(), 86_400);
        assert_eq!(TimeSpan::from_secs(1), TimeSpan::new(NANOS_PER_SEC));
        assert!(TimeSpan::ZERO < TICK && DAY < LONGEST);
    }

    #[test]
    fn spans_build_from_and_read_as_parts_of_a_second() {
        const BLINK: TimeSpan = TimeSpan::from_millis(250);
        assert_eq!(4 * BLINK, TimeSpan::from_secs(1));
        assert_eq!(TimeSpan::from_micros(250_000), BLINK);
        assert_eq!(TimeSpan::from_nanos(250_000_000), BLINK);
        assert_eq!(
            TimeSpan::from_duration(Duration::from_millis(250)),
            Some(BLINK)
        );

        let span = TimeSpan::from_secs(1) + TimeSpan::from_nanos(999_999_999);
        assert_eq!(span.as_secs(), 1);
        assert_eq!(span.as_millis(), 1_999);
        assert_eq!(span.as_micros(), 1_999_999);
        assert_eq!(span.as_nanos(), 1_999_999_999);

        // Each accessor reads the whole range, as `Duration`'s do.
        assert_eq!(LONGEST.as_nanos(), Duration::from(LONGEST).as_nanos());
        assert_eq!(LONGEST.as_micros(), Duration::from(LONGEST).as_micros());
        assert_eq!(LONGEST.as_millis(), Duration::from(LONGEST).as_millis());
        assert_eq!(LONGEST.as_secs(), Duration::from(LONGEST).as_secs());
        assert_eq!(
            TimeSpan::from_nanos(u64::MAX).as_nanos(),
            u64::MAX as u128
        );
    }

    #[test]
    #[should_panic(expected = "overflow in TimeSpan constructor")]
    fn a_span_of_millis_past_the_range_panics() {
        let _ = TimeSpan::from_millis(u64::MAX);
    }

    #[test]
    fn spans_divide() {
        let hour = TimeSpan::from_hours(1);
        let elapsed = TimeSpan::from_mins(150);
        assert_eq!(
            elapsed.checked_div_rem(hour),
            Some((2, TimeSpan::from_mins(30)))
        );
        assert_eq!(elapsed / hour, 2);
        assert_eq!(elapsed % hour, TimeSpan::from_mins(30));
        assert_eq!(hour.checked_div_rem(elapsed), Some((0, hour)));
        assert_eq!(
            elapsed.checked_div_rem(elapsed),
            Some((1, TimeSpan::ZERO))
        );
        assert_eq!(elapsed.checked_div_rem(TimeSpan::ZERO), None);
        assert_eq!(
            LONGEST.checked_div_rem(TICK),
            Some((u64::MAX, TimeSpan::ZERO))
        );

        assert_eq!(hour / 4, TimeSpan::from_mins(15));
        assert_eq!(hour.checked_div(4), Some(TimeSpan::from_mins(15)));
        assert_eq!(TICK / 2, TimeSpan::ZERO);
        assert_eq!(hour.checked_div(0), None);

        let mut span = hour;
        span /= 2;
        span *= 3;
        assert_eq!(span, TimeSpan::from_mins(90));
        span %= hour;
        assert_eq!(span, TimeSpan::from_mins(30));
    }

    #[test]
    #[should_panic(expected = "division of time span by zero")]
    fn dividing_a_span_by_zero_panics() {
        let _ = DAY / 0;
    }

    #[test]
    #[should_panic(expected = "division of time span by zero time span")]
    fn dividing_a_span_by_no_time_panics() {
        let _ = DAY / TimeSpan::ZERO;
    }

    #[test]
    #[should_panic(expected = "remainder of time span by zero time span")]
    fn the_remainder_of_a_span_by_no_time_panics() {
        let _ = DAY % TimeSpan::ZERO;
    }

    #[test]
    fn timepoints_convert_to_and_from_unix_nanoseconds() {
        const START: TimePoint =
            TimePoint::from_unix_nanos(1_700_000_000_500_000_000);
        assert_eq!(START.as_unix_nanos(), 1_700_000_000_500_000_000);
        assert_eq!(
            START,
            TimePoint::UNIX_EPOCH
                + TimeSpan::from_secs(1_700_000_000)
                + TimeSpan::from_millis(500)
        );
        assert_eq!(TimePoint::from_unix_nanos(0), TimePoint::UNIX_EPOCH);
        assert_eq!(TimePoint::UNIX_EPOCH.as_unix_nanos(), 0);
        assert_eq!(
            TimePoint::from_unix_nanos(TimePoint::MAX.as_unix_nanos()),
            TimePoint::MAX
        );
    }

    #[test]
    fn the_latest_timepoint_is_never() {
        let never = TimePoint::MAX;
        assert!(TimePoint::from_unix_nanos(u64::MAX - 1) < never);
        assert_eq!(never.checked_add(TICK), None);
        assert_eq!(never.saturating_add(DAY), never);
        assert_eq!(TimePoint::UNIX_EPOCH.saturating_add(TimeSpan::MAX), never);
        assert_eq!(never - TimePoint::UNIX_EPOCH, TimeSpan::MAX);
    }

    #[test]
    fn heights_convert_to_and_from_blocks() {
        const EXPIRY: BlockHeight = BlockHeight::from_blocks(1_000);
        assert_eq!(EXPIRY.as_blocks(), 1_000);
        assert_eq!(BlockHeight::ZERO + 1_000, EXPIRY);
        assert_eq!(EXPIRY - BlockHeight::ZERO, 1_000);
        assert_eq!(BlockHeight::ZERO.as_blocks(), 0);
        assert_eq!(BlockHeight::MAX.as_blocks(), i64::MAX);
        assert_eq!(BlockHeight::MAX.checked_add(1), None);
        assert!(EXPIRY < BlockHeight::MAX);
    }

    #[cfg(feature = "std")]
    #[test]
    fn a_height_displays_as_its_number_of_blocks() {
        extern crate alloc;
        use alloc::format;

        assert_eq!(format!("{}", height(1_000)), "1000");
        assert_eq!(format!("{:>6}", height(-42)), "   -42");
    }

    #[test]
    #[should_panic(expected = "overflow in TimeSpan constructor")]
    fn a_span_past_the_range_panics() {
        let _ = TimeSpan::from_days(u64::MAX);
    }

    #[test]
    fn spans_convert_to_and_from_durations() {
        assert_eq!(Duration::from(DAY), Duration::from_secs(86_400));
        assert_eq!(
            TimeSpan::from_duration(Duration::from_secs(86_400)),
            Some(DAY)
        );
        let short = Duration::from_millis(1_500);
        assert_eq!(
            Duration::from(TimeSpan::from_duration(short).unwrap()),
            short
        );
        assert_eq!(
            TimeSpan::from_duration(Duration::from(LONGEST)),
            Some(LONGEST)
        );
        assert_eq!(
            TimeSpan::from_duration(
                Duration::from(LONGEST) + Duration::from(TICK)
            ),
            None
        );
        assert_eq!(TimeSpan::from_duration(Duration::MAX), None);
    }

    #[test]
    fn spans_add_and_scale() {
        let minute = TimeSpan::from_mins(1);
        let mut span = minute + TimeSpan::from_secs(30);
        assert_eq!(span, TimeSpan::from_secs(90));
        span -= TimeSpan::from_secs(30);
        span += minute;
        assert_eq!(span, 2 * minute);
        assert_eq!(minute * 2, 2 * minute);

        assert_eq!(LONGEST.checked_add(TICK), None);
        assert_eq!(TimeSpan::ZERO.checked_sub(TICK), None);
        assert_eq!(LONGEST.checked_mul(2), None);
        assert_eq!(minute.checked_mul(60), Some(TimeSpan::from_hours(1)));
    }

    #[test]
    #[should_panic(expected = "overflow when adding time spans")]
    fn a_sum_of_spans_past_the_range_panics() {
        let _ = LONGEST + TICK;
    }

    #[test]
    #[should_panic(expected = "overflow when subtracting time spans")]
    fn a_negative_span_panics() {
        let _ = TimeSpan::ZERO - TICK;
    }

    #[test]
    #[should_panic(expected = "overflow when multiplying time span")]
    fn a_scaled_span_past_the_range_panics() {
        let _ = LONGEST * 2;
    }

    #[test]
    fn timepoint_plus_and_minus_span() {
        let now = timepoint(1_000);
        let deadline = now + 7 * TICK;
        assert_eq!(deadline, timepoint(1_007));
        assert!(now < deadline);
        assert_eq!(deadline - 7 * TICK, now);
        assert_eq!(&deadline - 7 * TICK, now);
        assert_eq!(&now + 7 * TICK, deadline);

        let mut moving = now;
        moving += 10 * TICK;
        moving -= 3 * TICK;
        assert_eq!(moving, timepoint(1_007));

        assert_eq!(
            TimePoint::UNIX_EPOCH + TimeSpan::from_secs(5),
            timepoint(5 * NANOS_PER_SEC)
        );
    }

    #[test]
    fn timepoint_difference_and_its_forms() {
        let start = timepoint(100);
        let end = timepoint(250);
        assert_eq!(end - start, 150 * TICK);
        assert_eq!(&end - &start, 150 * TICK);
        assert_eq!(end - &start, 150 * TICK);
        assert_eq!(&end - start, 150 * TICK);
        assert_eq!(end.duration_since(start), 150 * TICK);
        assert_eq!(end.checked_duration_since(start), Some(150 * TICK));

        assert_eq!(start.duration_since(end), TimeSpan::ZERO);
        assert_eq!(start.checked_duration_since(end), None);
    }

    #[test]
    #[should_panic(expected = "overflow when subtracting timepoints")]
    fn subtracting_a_later_timepoint_panics() {
        let _ = timepoint(100) - timepoint(250);
    }

    #[test]
    #[should_panic(expected = "overflow when subtracting timepoints")]
    fn subtracting_a_later_timepoint_by_reference_panics() {
        let _ = &timepoint(100) - &timepoint(250);
    }

    #[test]
    fn timepoint_checked_and_saturating_forms() {
        let late = timepoint(u64::MAX - 1);
        assert_eq!(late.checked_add(TICK), Some(timepoint(u64::MAX)));
        assert_eq!(late.checked_add(2 * TICK), None);
        assert_eq!(late.saturating_add(DAY), timepoint(u64::MAX));
        assert_eq!(timepoint(0).saturating_add(LONGEST), timepoint(u64::MAX));

        let early = timepoint(1);
        assert_eq!(early.checked_sub(TICK), Some(TimePoint::UNIX_EPOCH));
        assert_eq!(early.checked_sub(2 * TICK), None);
        assert_eq!(early.saturating_sub(DAY), TimePoint::UNIX_EPOCH);
    }

    #[test]
    #[should_panic(expected = "overflow when adding time span to timepoint")]
    fn timepoint_add_overflow_panics() {
        let _ = timepoint(u64::MAX) + TICK;
    }

    #[test]
    #[should_panic(
        expected = "overflow when subtracting time span from timepoint"
    )]
    fn timepoint_sub_before_epoch_panics() {
        let _ = TimePoint::UNIX_EPOCH - TICK;
    }

    /// Walks every day a timepoint can fall on and checks that each date
    /// follows the one before it in the Gregorian calendar, which is
    /// independent of how `civil_from_days` computes them.
    #[test]
    fn every_representable_day_follows_the_one_before() {
        fn days_in(year: u64, month: u64) -> u64 {
            let leap = year.is_multiple_of(4)
                && (!year.is_multiple_of(100) || year.is_multiple_of(400));
            match month {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            }
        }

        let last_day = u64::MAX / NANOS_PER_SEC / 86_400;
        let mut date = (1970, 1, 1);
        assert_eq!(civil_from_days(0), date);
        for days in 1..=last_day {
            let (year, month, day) = date;
            date = if day < days_in(year, month) {
                (year, month, day + 1)
            } else if month < 12 {
                (year, month + 1, 1)
            } else {
                (year + 1, 1, 1)
            };
            assert_eq!(
                civil_from_days(days),
                date,
                "{days} days after the epoch"
            );
        }
        assert_eq!(date, (2554, 7, 21));
    }

    #[cfg(feature = "xdrs")]
    #[test]
    fn a_span_encodes_as_a_timepoint_does() {
        let span = TimeSpan::from_secs(90);
        let bytes = xdrs::cxs::encode(&span).unwrap();
        assert_eq!(
            bytes,
            xdrs::cxs::encode(&(TimePoint::UNIX_EPOCH + span)).unwrap()
        );
        assert_eq!(xdrs::cxs::decode::<TimeSpan>(&bytes).unwrap(), span);
    }

    #[test]
    fn height_plus_and_minus_blocks() {
        let now = height(1_000);
        let expiry = &now + 100;
        assert_eq!(expiry, height(1_100));
        assert!(now < expiry);
        assert_eq!(&expiry - 100, now);
        assert_eq!(expiry - 100, now);

        let mut moving = now;
        moving += 10;
        moving -= 3;
        assert_eq!(moving, height(1_007));
    }

    #[test]
    fn height_difference_is_signed() {
        let earlier = height(100);
        let later = height(250);
        assert_eq!(&later - &earlier, 150);
        assert_eq!(later - &earlier, 150);
        assert_eq!(&later - earlier, 150);
        assert_eq!(later - earlier, 150);
        assert_eq!(later.blocks_since(earlier), 150);
        assert_eq!(&earlier - &later, -150);
        assert_eq!(earlier.checked_blocks_since(later), Some(-150));
        assert_eq!(height(i64::MAX).checked_blocks_since(height(-1)), None);
    }

    #[test]
    fn heights_step_to_their_neighbours() {
        assert_eq!(height(6).after(), height(7));
        assert_eq!(height(6).before(), height(5));
        assert_eq!(height(i64::MAX - 1).after(), BlockHeight::MAX);
    }

    #[test]
    #[should_panic(expected = "no block height follows the highest")]
    fn the_highest_height_has_none_after_it() {
        let _ = BlockHeight::MAX.after();
    }

    #[test]
    #[should_panic(expected = "no block height precedes the lowest")]
    fn the_lowest_height_has_none_before_it() {
        let _ = height(i64::MIN).before();
    }

    #[test]
    fn a_height_follows_only_the_one_right_below_it() {
        assert!(height(6).follows(height(5)));
        assert!(!height(6).follows(height(6)));
        assert!(!height(6).follows(height(4)));
        assert!(!height(5).follows(height(6)));
        // Nothing follows the highest height, and the lowest follows nothing.
        assert!(!height(i64::MIN).follows(BlockHeight::MAX));
    }

    #[test]
    fn heights_run_up_to_but_not_the_end() {
        assert!(height(3).until(height(6)).eq([
            height(3),
            height(4),
            height(5)
        ]));
        assert_eq!(height(6).until(height(6)).count(), 0);
        assert_eq!(height(7).until(height(6)).count(), 0);
        assert!(
            height(i64::MAX - 1)
                .until(BlockHeight::MAX)
                .eq([height(i64::MAX - 1)])
        );
    }

    #[test]
    fn only_a_non_negative_height_is_a_u64() {
        assert_eq!(BlockHeight::ZERO.to_u64(), Some(0));
        assert_eq!(height(7).to_u64(), Some(7));
        assert_eq!(BlockHeight::MAX.to_u64(), Some(i64::MAX as u64));
        assert_eq!(height(-1).to_u64(), None);
    }

    #[test]
    fn height_checked_forms() {
        let top = height(i64::MAX);
        assert_eq!(top.checked_add(1), None);
        assert_eq!(top.checked_sub(1), Some(height(i64::MAX - 1)));
        assert_eq!(height(i64::MIN).checked_sub(1), None);
    }

    #[test]
    #[should_panic(expected = "overflow when adding blocks to height")]
    fn height_add_overflow_panics() {
        let _ = height(i64::MAX) + 1;
    }

    #[test]
    #[should_panic(expected = "overflow when subtracting block heights")]
    fn height_difference_overflow_panics() {
        let _ = height(i64::MAX) - height(-1);
    }
}
