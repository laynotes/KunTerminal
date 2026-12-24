mod ai_context;
pub mod aliases;
pub mod frame;
pub mod models;

pub use ai_context::AiContextSettings;
pub use aliases::{
    ALIAS_CONFLICT_MARKER, ALIAS_SHELLS, AliasInjection, CommandAlias, alias_injection,
    alias_sync_injection, command_key, effective_aliases, normalize_alias, shell_label,
    shell_supported, validate_command_aliases,
};
pub use frame::{Frame, FrameKind, MAX_FRAME_LEN, ProtoError, decode_frame, encode_frame};
pub use models::*;
