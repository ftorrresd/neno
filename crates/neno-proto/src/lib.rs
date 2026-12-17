//! The bridge protocol shared by the Client and neno-server.

/// The revision of the bridge protocol this Release speaks. Within a Client's
/// supported range, a newer revision only adds things (ADR 0009). It is part
/// of the Release identity.
pub const PROTOCOL_REVISION: u32 = 1;
