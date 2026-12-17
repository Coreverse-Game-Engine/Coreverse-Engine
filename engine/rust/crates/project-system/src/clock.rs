//! The clock of the project system.

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Now as an RFC 3339 timestamp in UTC (`2026-12-12T09:30:00.123456789Z`); empty if the clock cannot be formatted.
pub(crate) fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}
