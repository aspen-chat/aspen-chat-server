import { allowLoopbackPlainText } from "@aspen/protocol";
import { afterEach, describe, expect, it } from "vitest";
import { rememberServerUrl, startingServer } from "./config";

describe("startingServer", () => {
  afterEach(() => {
    window.localStorage.clear();
    allowLoopbackPlainText(false);
  });

  it("uses the page's origin on the web, whatever was remembered", () => {
    // The test page is served over plain HTTP at this machine, as a development build's is.
    allowLoopbackPlainText(true);
    expect(startingServer("web")).toEqual({ kind: "known", url: window.location.origin });
    rememberServerUrl("https://chat.example.org");
    expect(startingServer("web")).toEqual({ kind: "known", url: window.location.origin });
  });

  it("says a page opened over plain HTTP outside a development build is one it cannot use", () => {
    expect(new URL(window.location.origin).protocol).toBe("http:");
    expect(startingServer("web")).toEqual({
      kind: "insecurePage",
      origin: window.location.origin,
    });
    // Another deployment could never be the answer on the web, so none remembered is offered.
    rememberServerUrl("https://chat.example.org");
    expect(startingServer("web").kind).toBe("insecurePage");
  });

  it("uses the remembered server in a shell without a meaningful origin", () => {
    expect(startingServer("desktop")).toEqual({ kind: "ask" });
    rememberServerUrl("https://chat.example.org");
    expect(startingServer("desktop")).toEqual({ kind: "known", url: "https://chat.example.org" });
    expect(startingServer("mobile")).toEqual({ kind: "known", url: "https://chat.example.org" });
  });

  it("forgets a server remembered over plain HTTP, so the person is asked again", () => {
    rememberServerUrl("http://192.168.1.20:8000");
    expect(startingServer("mobile")).toEqual({ kind: "ask" });
    expect(startingServer("desktop")).toEqual({ kind: "ask" });
  });
});
