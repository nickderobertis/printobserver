/**
 * The client every generated method is a method of.
 *
 * It carries three things and no more: where the supervisor is, what
 * authenticates to it, and who this client acts as. The third is why no
 * generated method takes an actor: a call cannot act as somebody the client is
 * not.
 *
 * The one request this makes goes through the platform's own `fetch` rather
 * than a dependency. This client speaks to a supervisor over a loopback or a
 * local network — the supervisor is the thing beside the printer — and a
 * package a supervision tool takes as a dependency is better without a
 * transport stack of its own.
 */

import type {
  ActionAnswer,
  Actor,
  HoldRefusedAnswer,
  Range,
  RecoveryAnswer,
  RecoveryRejection,
  RejectionReason,
  SpoolCommandAnswer,
} from "./contract.ts";
import { GeneratedClient } from "./contract.ts";
import { conforms } from "./shapes.ts";
import { PrinterRefused, Refused, Rejected, Unreachable, Unreadable } from "./surface.ts";

/** The status a rejected action is answered under. */
const REJECTED_STATUS = 409;

/** The status an action the machine itself refused is answered under. */
const MACHINE_REFUSED_STATUS = 502;

/** The status a read or a write that was carried out is answered under. */
const SUCCESS_STATUS = 200;

/** The media type every operation takes a body in and answers in. */
const MEDIA_TYPE = "application/json";

/** How this client is pointed at one supervisor. */
export interface ClientOptions {
  /**
   * Where the supervisor answers, as its own configuration writes it —
   * `http://127.0.0.1:8420` — or as a bare `host:port`.
   */
  server: string;
  /** Who this client acts as. */
  actor: Actor;
  /**
   * What authenticates to it. The supervisor serves no versioned operation to a
   * caller that does not present a credential it admits — the operator's, whose
   * verifier it is configured with and which `printobserver credential issue`
   * issues, or the one a supervision turn is handed — and a call it refuses for
   * that throws `Refused` with status 401. A call whose actor is not the
   * identity that credential is throws it with status 403.
   */
  credential?: string;
}

/**
 * A typed client of one printobserver supervisor.
 *
 * One method per public operation that supervisor serves, each generated from
 * the same checked-in description the server's own routes are folded out of.
 */
export class Client extends GeneratedClient {
  /** Where the supervisor answers, as an origin this client fetches from. */
  readonly origin: string;
  /** What authenticates to it, where anything does. */
  readonly credential: string | undefined;

  constructor(options: ClientOptions) {
    super(options.actor);
    this.origin = origin(options.server);
    this.credential = options.credential;
  }

  protected override async call<T>(
    method: string,
    target: string,
    asked: Array<[string, string]>,
    sending: Record<string, unknown> | undefined,
    answer: string,
  ): Promise<T> {
    const headers: Record<string, string> = { Accept: MEDIA_TYPE };
    if (sending !== undefined) {
      headers["Content-Type"] = MEDIA_TYPE;
    }
    if (this.credential !== undefined) {
      headers.Authorization = `Bearer ${this.credential}`;
    }

    let answered: Response;
    try {
      answered = await fetch(`${this.origin}${written(target, asked)}`, {
        method,
        headers,
        ...(sending === undefined ? {} : { body: JSON.stringify(sending) }),
      });
    } catch (unreachable) {
      throw new Unreachable(this.origin, String(unreachable));
    }
    const said = await answered.text();

    if (answered.status === SUCCESS_STATUS) {
      const parsed: unknown = document<unknown>(answered.status, said);
      if (!conforms(parsed, answer)) {
        throw new Unreadable(answered.status, `the supervisor answered no ${answer}`);
      }
      // Held above to the type the contracts declare for this answer.
      return parsed as T;
    }
    if (answered.status === REJECTED_STATUS) {
      throw rejection(answered.status, said);
    }
    if (answered.status === MACHINE_REFUSED_STATUS) {
      throw machineRefusal(answered.status, said);
    }
    throw new Refused(answered.status, refusalText(said));
  }
}

/** One supervisor's address, as an origin `fetch` takes. */
function origin(server: string): string {
  const trimmed = server.trim().replace(/\/+$/, "");
  return trimmed.startsWith("http://") || trimmed.startsWith("https://")
    ? trimmed
    : `http://${trimmed}`;
}

/** The request target one call is made to, with what it asks for. */
function written(path: string, asked: Array<[string, string]>): string {
  if (asked.length === 0) {
    return path;
  }
  const query = asked
    .map(([name, value]) => `${encodeURIComponent(name)}=${encodeURIComponent(value)}`)
    .join("&");
  return `${path}?${query}`;
}

/** One answer, parsed. */
function document<T>(status: number, said: string): T {
  try {
    return JSON.parse(said) as T;
  } catch (unreadable) {
    throw new Unreadable(status, String(unreadable));
  }
}

/** What the supervisor said about a request it will not act on. */
function refusalText(said: string): string {
  try {
    const answer: unknown = JSON.parse(said);
    if (typeof answer === "object" && answer !== null && "error" in answer) {
      const stated = (answer as { error: unknown }).error;
      if (typeof stated === "string") {
        return stated;
      }
    }
  } catch {
    return "it said nothing this client can read";
  }
  return "it said nothing this client can read";
}

/** Whether one parsed value is a JSON object, whose members can then be read. */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The answer type a refused document declares itself as by its members: an
 * action's answer carries its record, a recovery's names its action beside its
 * decision, that of keeping a setting names the setting beside it, and a spool
 * command's carries its decision at the top.
 */
function answerType(document: unknown): string {
  if (isObject(document) && "record" in document) {
    return "ActionAnswer";
  }
  if (isObject(document) && "action" in document) {
    return "RecoveryAnswer";
  }
  if (isObject(document) && "setting" in document) {
    return "HoldRefusedAnswer";
  }
  return "SpoolCommandAnswer";
}

/** A refusal's value asked for and range allowed, when it ruled on a value. */
function boundsOf(refused: unknown): { requested?: number; allowed?: Range } {
  const bounds = isObject(refused) ? refused.out_of_bounds : undefined;
  if (!isObject(bounds) || typeof bounds.requested !== "number" || !isObject(bounds.allowed)) {
    return {};
  }
  const { min, max } = bounds.allowed;
  if (typeof min !== "number" || typeof max !== "number") {
    return {};
  }
  return { requested: bounds.requested, allowed: { min, max } };
}

/**
 * The policy's own refusal, as the answer to it carries it.
 *
 * The whole answer is held to the type the contracts declare for it — every
 * member, every closed set of names and arms, every nested shape — before any
 * of it is handed on as that type.
 */
function rejection(status: number, said: string): Error {
  const answer: unknown = document<unknown>(status, said);
  const declared = answerType(answer);
  if (!isObject(answer) || !conforms(answer, declared)) {
    return new Unreadable(status, `the supervisor refused this and answered no ${declared}`);
  }
  const decision = isObject(answer.record) ? answer.record.decision : answer.decision;
  const refused = isObject(decision) ? decision.rejected : undefined;
  if (refused === undefined) {
    return new Unreadable(
      status,
      "the supervisor refused this action and answered a record whose decision is not a refusal",
    );
  }
  const bounds = boundsOf(refused);
  return new Rejected(
    // Held above to the refusal vocabulary its answer type declares.
    refused as RejectionReason | RecoveryRejection,
    bounds.requested,
    bounds.allowed,
    // Held above to the answer type it declares itself as.
    answer as unknown as ActionAnswer | SpoolCommandAnswer | RecoveryAnswer | HoldRefusedAnswer,
  );
}

/**
 * The machine's own refusal of an action the policy accepted.
 *
 * A recovery the machine refused carries no action record, and arrives as the
 * supervisor's own words for it: a recovery answer whose decision was carried
 * out and failed at the printer. Either answer is held to the type the
 * contracts declare for it before any of it is handed on.
 */
function machineRefusal(status: number, said: string): Error {
  const answered: unknown = document<unknown>(status, said);
  const declared = answerType(answered);
  if (
    declared === "SpoolCommandAnswer" ||
    declared === "HoldRefusedAnswer" ||
    !isObject(answered) ||
    !conforms(answered, declared)
  ) {
    return new Unreadable(
      status,
      "the supervisor answered a refusal carrying neither a record nor words",
    );
  }
  if (declared === "RecoveryAnswer") {
    const { decision, detail } = answered;
    const executed = isObject(decision) ? decision.executed : undefined;
    if (!isObject(executed) || !isObject(executed.failed) || typeof detail !== "string") {
      return new Unreadable(
        status,
        "the supervisor answered a machine refusal of a recovery that did not fail",
      );
    }
    return new Refused(status, detail);
  }
  return new PrinterRefused(
    typeof answered.printer_refusal === "string"
      ? answered.printer_refusal
      : "it said nothing this client can read",
    // Held above to the answer type it declares itself as.
    answered as unknown as ActionAnswer,
  );
}
