/**
 * Re-exports canonical generated `north.domain@3` types and defines WASM error helpers.
 */
export {
  GENERATED_NORTH_DOMAIN_IDENTITY,
  isNorthFrame,
} from "./generated.ts";
export type {
  ExtensionResourceRef,
  NorthActivity,
  NorthAgent,
  NorthAgentDescriptor,
  NorthAgentId,
  NorthAgentWorkspaceScope,
  NorthAttachAccess,
  NorthAttachment,
  NorthAttachmentId,
  NorthCallId,
  NorthDiscoveryResult,
  NorthErrorCode,
  NorthEvent,
  NorthExecutionAccepted,
  NorthExecutionId,
  NorthExecutionLifecycle,
  NorthExecutionObservation,
  NorthExecutionOutcome,
  NorthExtensionPart,
  NorthFrame,
  NorthFrameHeader,
  NorthInteractionAnswer,
  NorthInteractionId,
  NorthInteractionRequest,
  NorthInvocationId,
  NorthMessage,
  NorthMessageEvent,
  NorthMessageId,
  NorthOperationContractId,
  NorthPart,
  NorthProtocolError,
  NorthRaepSessionTarget,
  NorthReplayGap,
  NorthRequest,
  NorthResource,
  NorthResourceKind,
  NorthResourceRef,
  NorthResponse,
  NorthRole,
  NorthSessionId,
  NorthSessionTarget,
  NorthStandardErrorCode,
  NorthStreamEvent,
  NorthStreamId,
  NorthStreamPosition,
  NorthTextPart,
} from "./generated.ts";

export type NorthWasmErrorKind =
  | "configuration"
  | "transport"
  | "deadline"
  | "capacity"
  | "backpressure"
  | "protocol"
  | "gap"
  | "replay_expired"
  | "interrupted"
  | "closed"
  | "domain_mismatch"
  | "negotiation";

const VALID_ERROR_KINDS: ReadonlySet<string> = new Set<NorthWasmErrorKind>([
  "configuration",
  "transport",
  "deadline",
  "capacity",
  "backpressure",
  "protocol",
  "gap",
  "replay_expired",
  "interrupted",
  "closed",
  "domain_mismatch",
  "negotiation",
]);

export class NorthWasmError extends Error {
  readonly kind: NorthWasmErrorKind;

  constructor(kind: NorthWasmErrorKind, message: string, cause?: unknown) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = "NorthWasmError";
    this.kind = kind;
  }
}

export function parseWasmError(error: unknown): NorthWasmError {
  if (error instanceof NorthWasmError) {
    return error;
  }
  const raw = typeof error === "string" ? error : error instanceof Error ? error.message : "";
  try {
    const parsed = JSON.parse(raw) as { kind?: unknown; message?: unknown };
    if (
      typeof parsed.kind === "string" &&
      VALID_ERROR_KINDS.has(parsed.kind) &&
      typeof parsed.message === "string"
    ) {
      return new NorthWasmError(parsed.kind as NorthWasmErrorKind, parsed.message, error);
    }
  } catch {
    // Fall through to generic transport error below.
  }
  return new NorthWasmError("transport", raw || "browser WASM operation failed", error);
}
