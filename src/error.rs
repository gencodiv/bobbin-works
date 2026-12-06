//! Typed errors with machine-readable codes.
//!
//! Validation lives at the boundary: inside the system types are trusted and
//! logic is pure. Every failure carries a stable code, the offending context
//! (resource and zone when relevant), and a human message. Errors never carry
//! only a message string.

use std::fmt;

/// Stable, machine-readable error code for every failure mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    /// A site referenced an IANA zone name that could not be resolved.
    InvalidZone,
    /// A local wall-clock time fell inside a spring-forward gap and does not exist.
    NonexistentLocalTime,
    /// An interval whose end is not strictly after its start.
    NonPositiveDuration,
    /// Two downtime events with the same resource overlap.
    OverlappingDowntime,
    /// An event is not fully contained in an available shift interval.
    UnattributedEvent,
    /// A downtime event references an unknown reason code.
    UnknownReasonCode,
    /// The input failed to parse or referenced an unknown name.
    InvalidInput,
    /// A resource declared a concurrency greater than one, which v1 does not schedule.
    UnsupportedCapacity,
    /// The bottleneck is a middle operation, whose timeline is out of v1 scope.
    UnsupportedTimeline,
    /// A route revisits a resource; reentrant routes are out of v1 scope.
    UnsupportedRoute,
    /// Order or demand arithmetic overflowed the supported range.
    ArithmeticOverflow,
    /// An operation precedence graph contains a cycle.
    CyclicPrecedence,
    /// A line balance cannot meet the takt time or the station count limit.
    InfeasibleBalance,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidZone => "InvalidZone",
            ErrorCode::NonexistentLocalTime => "NonexistentLocalTime",
            ErrorCode::NonPositiveDuration => "NonPositiveDuration",
            ErrorCode::OverlappingDowntime => "OverlappingDowntime",
            ErrorCode::UnattributedEvent => "UnattributedEvent",
            ErrorCode::UnknownReasonCode => "UnknownReasonCode",
            ErrorCode::InvalidInput => "InvalidInput",
            ErrorCode::UnsupportedCapacity => "UnsupportedCapacity",
            ErrorCode::UnsupportedTimeline => "UnsupportedTimeline",
            ErrorCode::UnsupportedRoute => "UnsupportedRoute",
            ErrorCode::ArithmeticOverflow => "ArithmeticOverflow",
            ErrorCode::CyclicPrecedence => "CyclicPrecedence",
            ErrorCode::InfeasibleBalance => "InfeasibleBalance",
        }
    }
}

/// A typed error carrying a code, a human message, and the resource and zone
/// that produced it when relevant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BobbinError {
    pub code: ErrorCode,
    pub message: String,
    pub resource: Option<String>,
    pub zone: Option<String>,
}

impl BobbinError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        BobbinError {
            code,
            message: message.into(),
            resource: None,
            zone: None,
        }
    }

    pub fn resource(mut self, resource: impl Into<String>) -> Self {
        self.resource = Some(resource.into());
        self
    }

    pub fn zone(mut self, zone: impl Into<String>) -> Self {
        self.zone = Some(zone.into());
        self
    }
}

impl fmt::Display for BobbinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)?;
        if let Some(r) = &self.resource {
            write!(f, " [resource: {}]", r)?;
        }
        if let Some(z) = &self.zone {
            write!(f, " [zone: {}]", z)?;
        }
        Ok(())
    }
}

impl std::error::Error for BobbinError {}
