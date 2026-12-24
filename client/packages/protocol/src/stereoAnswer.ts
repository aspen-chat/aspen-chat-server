// What the client sets in its own answer before applying it.
//
// A receiver decodes each section by its own answer for the section's payload type: a browser
// makes a section's decoders from its local description, and the answer it writes names none of
// the offer's `stereo=1`, so a share's sound, offered in stereo, would be decoded in mono. The
// answer says `stereo=1` (RFC 7587 §7.1: the receiver prefers stereo) on the Opus payload type of
// each section carrying a share's sound, before `setLocalDescription`.
//
// A share's sound offered under the payload type the microphones also have is answered as
// written, since sections bundled on one transport must give a payload type one configuration
// (RFC 8843 §7.1).
//
// `spec/stereo_answer_vectors.json` holds this to the call engine's
// `voice_client::answer::stereo_answer`.

/** A description's lines by section: the session's, then each media section's from its `m=`. */
interface Described {
  readonly session: string[];
  readonly media: Section[];
}

/** A media section's lines, its `m=` line first. */
type Section = [string, ...string[]];

/** Splits `sdp` into its lines (RFC 8866 §5: each ends in CRLF) and its sections. */
function described(sdp: string): Described {
  const lines = sdp.split("\r\n");
  if (lines.at(-1) === "") {
    lines.pop();
  }
  const session: string[] = [];
  const media: Section[] = [];
  for (const line of lines) {
    const current = media.at(-1);
    if (line.startsWith("m=")) {
      media.push([line]);
    } else if (current === undefined) {
      session.push(line);
    } else {
      current.push(line);
    }
  }
  return { session, media };
}

/** An attribute line's name and value (`a=<name>:<value>`, or `a=<name>` with none). */
function attribute(line: string): { name: string; value: string | null } | null {
  if (!line.startsWith("a=")) {
    return null;
  }
  const rest = line.slice(2);
  const colon = rest.indexOf(":");
  return colon === -1
    ? { name: rest, value: null }
    : { name: rest.slice(0, colon), value: rest.slice(colon + 1) };
}

/** A value of the form `<payload type> <rest>`, as `a=rtpmap` and `a=fmtp` have. */
function ofPayloadType(value: string | null): { payloadType: string; rest: string } | null {
  if (value === null) {
    return null;
  }
  const space = value.indexOf(" ");
  return space === -1 ? null : { payloadType: value.slice(0, space), rest: value.slice(space + 1) };
}

/** The payload types an `m=` line names (`<media> <port> <proto> <fmt> ...`, RFC 8866 §5.14). */
function formats(mLine: string): string[] {
  return mLine.slice(2).split(" ").slice(3);
}

function midOf(section: readonly string[]): string | null {
  for (const line of section) {
    const parsed = attribute(line);
    if (parsed?.name === "mid") {
      return parsed.value;
    }
  }
  return null;
}

/** The Opus payload types a section's `a=rtpmap` lines name, the encoding matched without case. */
function opusPayloadTypes(section: readonly string[]): string[] {
  const found: string[] = [];
  for (const line of section) {
    const parsed = attribute(line);
    if (parsed?.name !== "rtpmap") {
      continue;
    }
    const mapped = ofPayloadType(parsed.value);
    const encoding = mapped?.rest.split("/")[0];
    if (mapped !== null && encoding?.toLowerCase() === "opus") {
      found.push(mapped.payloadType);
    }
  }
  return found;
}

/** `params` (an `a=fmtp` value's after its payload type) with `stereo=1`. */
function withStereo(params: string): string {
  const parsed = params
    .split(";")
    .map((param) => param.trim())
    .filter((param) => param !== "")
    .map((param) => {
      const equals = param.indexOf("=");
      return equals === -1
        ? { name: param, value: "" }
        : { name: param.slice(0, equals).trim(), value: param.slice(equals + 1).trim() };
    });
  const stereo = parsed.find((param) => param.name.toLowerCase() === "stereo");
  if (stereo === undefined) {
    parsed.push({ name: "stereo", value: "1" });
  } else {
    stereo.value = "1";
  }
  return parsed.map(({ name, value }) => (value === "" ? name : `${name}=${value}`)).join(";");
}

/** `section` with `stereo=1` among `payloadType`'s format parameters. */
function setStereo(section: string[], payloadType: string): void {
  for (const [at, line] of section.entries()) {
    const parsed = attribute(line);
    const fmtp = parsed?.name === "fmtp" ? ofPayloadType(parsed.value) : null;
    if (fmtp?.payloadType === payloadType) {
      section[at] = `a=fmtp:${payloadType} ${withStereo(fmtp.rest)}`;
      return;
    }
  }
  const rtpmap = section.findIndex((line) => {
    const parsed = attribute(line);
    return parsed?.name === "rtpmap" && ofPayloadType(parsed.value)?.payloadType === payloadType;
  });
  section.splice(rtpmap === -1 ? section.length : rtpmap + 1, 0, `a=fmtp:${payloadType} stereo=1`);
}

/**
 * `answer` with `stereo=1` on the Opus payload type of each section `shareSound` names by its
 * `a=mid`, where no other section has that payload type.
 */
export function stereoAnswer(answer: string, shareSound: readonly string[]): string {
  const { session, media } = described(answer);
  const carriesShare = (section: readonly string[]): boolean => {
    const mid = midOf(section);
    return mid !== null && shareSound.includes(mid);
  };
  const sharedElsewhere = new Set(
    media.filter((section) => !carriesShare(section)).flatMap((section) => formats(section[0])),
  );
  for (const section of media.filter(carriesShare)) {
    for (const payloadType of opusPayloadTypes(section)) {
      if (!sharedElsewhere.has(payloadType)) {
        setStereo(section, payloadType);
      }
    }
  }
  return [...session, ...media.flat()].map((line) => `${line}\r\n`).join("");
}
