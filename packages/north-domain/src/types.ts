/**
 * TypeScript contract types mirroring `crates/north-domain/src/` (`north.domain@2`).
 *
 * All outbound payloads are still strictly validated in Rust by
 * `north_domain::Request` inside `north-domain-wasm` before reaching the wire.
 */

export type NorthAgentId = string;
export type NorthMessageId = string;

export interface NorthAgent {
  readonly id: NorthAgentId;
  readonly name: string;
  readonly description: string | null;
}

export type NorthResource =
  | { readonly kind: "agent"; readonly resource: NorthAgentId }
  | { readonly kind: "message"; readonly resource: NorthMessageId };

export type NorthResourceKind = "agent" | "message";

export interface ExtensionResourceRef {
  readonly kind: string;
  readonly id: string;
}

export type NorthSessionTarget =
  | { readonly kind: "agent"; readonly value: NorthAgentId }
  | { readonly kind: "service" }
  | { readonly kind: "extension"; readonly value: ExtensionResourceRef };

export type NorthInteractionRequest =
  | { readonly kind: "approval"; readonly payload: Record<string, unknown> }
  | { readonly kind: "input"; readonly payload: Record<string, unknown> }
  | { readonly kind: "extension"; readonly payload: Record<string, unknown> };

export type NorthInteractionAnswer =
  | { readonly kind: "approval"; readonly payload: boolean }
  | { readonly kind: "input"; readonly payload: Record<string, unknown> }
  | { readonly kind: "extension"; readonly payload: Record<string, unknown> };

export type NorthMessageEvent =
  | { readonly kind: "opened"; readonly payload: NorthMessageId }
  | { readonly kind: "stream"; readonly payload: Record<string, unknown> }
  | { readonly kind: "closed"; readonly payload: NorthMessageId };

export type NorthActivity =
  | { readonly kind: "generating" }
  | { readonly kind: "reasoning" }
  | { readonly kind: "tool_execution"; readonly detail: string }
  | { readonly kind: "awaiting_interaction" }
  | { readonly kind: "extension"; readonly detail: string };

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
