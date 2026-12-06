//! Bobbin Works: finite-capacity production scheduling.
//!
//! Bobbin Works answers one question for a small factory: which resource is the
//! bottleneck, and how does the shift calendar and its downtime change the
//! answer. Every time fact is a half-open interval `[start, end)` on a
//! continuous UTC timeline. Shifts materialize from repeating patterns through
//! an IANA zone (so daylight saving is exact), downtime is an interval with a
//! reason code, available time is the shift union minus downtime, load is the
//! sum of demanded operation minutes, and the bottleneck is the resource whose
//! load meets or exceeds its available time.

pub mod balance;
pub mod calendar;
pub mod capacity;
pub mod error;
pub mod gantt;
pub mod interval;
pub mod model;
pub mod overtime;
pub mod report;
pub mod schedule;
pub mod zone;

pub use balance::{balance, BalanceInput, BalanceOutput, OperatorInput};
pub use error::{BobbinError, ErrorCode};
pub use model::{resolve, DowntimeCategory, LearningCurveInput, ScheduleInput};
pub use overtime::{overtime_plan, OvertimePlan};
pub use schedule::{buffer_color, schedule, BufferColor, ProductRamp, ScheduleOutput};
