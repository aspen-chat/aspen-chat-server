import * as protocol from "@aspen/protocol";
import type { PreferenceDefinition, PreferenceStorage } from "@aspen/protocol";
import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/preference_vectors.json";
import * as activity from "@/features/activity/filter";
import * as panes from "./paneSizes";

/** Where the definitions are: the protocol's, and the activity feed's own. */
const definitions = { ...protocol, ...activity } as unknown as Record<
  string,
  PreferenceDefinition<unknown>
>;

describe("the preferences both clients keep", () => {
  it("keeps device preferences under the prefix", async () => {
    const kept = new Map<string, string>();
    const storage: PreferenceStorage = {
      getItem: (key) => kept.get(key) ?? null,
      setItem: (key, value) => void kept.set(key, value),
      removeItem: (key) => void kept.delete(key),
    };
    await new protocol.PreferenceStore({ storage }).set(panes.CHANNEL_LIST.definition, {
      version: 1,
      width: 250,
    });
    expect([...kept.keys()]).toEqual([
      `${vectors.storagePrefix}${panes.CHANNEL_LIST.definition.key}`,
    ]);
  });

  it("offers the folder tints in order", () => {
    expect(protocol.FOLDER_COLORS).toEqual(vectors.folderColors);
  });

  it("offers the message text sizes and spacings in order", () => {
    expect(protocol.MESSAGE_TEXT_SIZES).toEqual(vectors.messageTextSizes);
    expect(protocol.MESSAGE_SPACINGS).toEqual(vectors.messageSpacings);
  });

  it.each(vectors.preferences)("defines $name as $key", ({ name, key, scope, fallback }) => {
    const definition = definitions[name];
    expect(definition).toBeDefined();
    expect({
      key: definition?.key,
      scope: definition?.scope,
      fallback: definition?.fallback,
    }).toEqual({ key, scope, fallback });
  });

  it("raises a volume no further than the vectors", () => {
    expect(protocol.MAX_USER_VOLUME).toBe(vectors.maxUserVolume);
  });

  it("speeds motion up no further than the vectors", () => {
    expect(protocol.MAX_MOTION_SPEED).toBe(vectors.maxMotionSpeed);
  });

  it.each(vectors.perUser)("defines $name as $key", ({ name, key, scope, fallback }) => {
    const user = "00000000-0000-7000-8000-000000000001";
    const make = (
      protocol as unknown as Record<string, (user: string) => PreferenceDefinition<unknown>>
    )[name];
    expect(make).toBeDefined();
    const definition = make?.(user);
    expect({
      key: definition?.key,
      scope: definition?.scope,
      fallback: definition?.fallback,
    }).toEqual({ key: key.replace("{user}", user), scope, fallback });
  });

  it.each(vectors.deviceChoices)("reads the device choice $raw", ({ raw, parsed }) => {
    expect(protocol.AUDIO_INPUT.parse(raw) ?? null).toEqual(parsed);
  });

  it.each(vectors.notificationChoices)(
    "reads the notification speaker's choice $raw",
    ({ raw, parsed }) => {
      expect(protocol.NOTIFICATION_OUTPUT.parse(raw) ?? null).toEqual(parsed);
    },
  );

  it.each(vectors.deviceResolution)(
    "resolves $choice among the devices",
    ({ choice, devices, resolved }) => {
      const parsed = protocol.AUDIO_INPUT.parse(choice);
      expect(parsed).toBeDefined();
      const held = devices.map(({ id, label }) => ({ deviceId: id, label }));
      expect(protocol.resolveDevice(parsed ?? protocol.DEFAULT_DEVICE, held)).toEqual(resolved);
    },
  );

  it.each(vectors.panes)(
    "sizes $name under $key",
    ({ name, key, version, fallback, coarseFallback, min, max }) => {
      const sizing = (panes as unknown as Record<string, panes.PaneSizing>)[name];
      expect(sizing).toBeDefined();
      expect({
        key: sizing?.definition.key,
        scope: sizing?.definition.scope,
        version: sizing?.version,
        fallback: sizing?.fallback,
        coarseFallback: sizing?.coarseFallback,
        min: sizing?.min,
        max: sizing?.max,
      }).toEqual({ key, scope: "device", version, fallback, coarseFallback, min, max });
    },
  );
});
