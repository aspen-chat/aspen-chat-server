import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Markdown } from "./Markdown";

const render = (content: string) => renderToStaticMarkup(<Markdown content={content} />);
const renderAfter = (content: string) =>
  renderToStaticMarkup(<Markdown content={content} after={<i>12:30</i>} />);
/** What follows the text, ending its last line or beside its last block. */
const inline = /<span class="message-after[^"]*"><i>12:30<\/i><\/span>/;
const beside = (block: string) =>
  new RegExp(`<div class="message-after-row">${block}\\s*${inline.source}</div>`);

describe("Markdown", () => {
  it("ends the last line of text with what follows it, wherever that line is", () => {
    expect(renderAfter("one\n\ntwo")).toMatch(new RegExp(`two${inline.source}</p></div>$`));
    expect(renderAfter("- a\n- b")).toMatch(new RegExp(`b${inline.source}</li>`));
    expect(renderAfter("> said\n> and more")).toMatch(
      new RegExp(`and more${inline.source}</p>\\s*</blockquote>`),
    );
    expect(renderAfter("# Heading")).toMatch(new RegExp(`Heading${inline.source}</h1>`));
    expect(renderAfter("one\n\ntwo").match(/message-after/g)).toHaveLength(1);
  });

  it("puts what follows code, a table, or a rule beside it", () => {
    expect(renderAfter("```\nlet x = 1;\n```")).toMatch(beside("<pre>.*</pre>"));
    expect(renderAfter("| a |\n| - |\n| b |")).toMatch(beside("<table>[^]*</table>"));
    expect(renderAfter("text\n\n***")).toMatch(beside("<hr/>"));
    expect(renderAfter("- a\n\n  ```\n  x\n  ```")).toMatch(
      new RegExp(`<li>[^]*${beside("<pre>.*</pre>").source}\\s*</li>`),
    );
  });

  it("draws nothing after text with nothing to follow it", () => {
    expect(render("one\n\n```\ncode\n```")).not.toContain('<span class="message-after');
    expect(render("plain")).toBe('<div class="message-body"><p>plain</p></div>');
  });

  it("renders GitHub-flavoured Markdown", () => {
    const html = render("**bold** _it_ `x < y` ~~gone~~\n\n- one\n- two");
    expect(html).toContain("<strong>bold</strong>");
    expect(html).toContain("<em>it</em>");
    expect(html).toContain("<code>x &lt; y</code>");
    expect(html).toContain("<del>gone</del>");
    expect(html).toContain("<li>one</li>");
  });

  it("links explicit URLs and bare domains, but not code", () => {
    const html = render("https://example.org/d or github.io/pages, not `main.rs` or `x.com`");
    expect(html).toContain('href="https://example.org/d"');
    expect(html).toContain('href="https://github.io/pages"');
    expect(html).not.toContain('href="https://x.com"');
    expect(html).toContain('target="_blank"');
    expect(html).toContain('rel="noreferrer noopener"');
  });

  it("shows a link named by its author's words as written, linking only its address", () => {
    const html = render("[my bank](https://evil.example/login) and <https://ok.example>");
    expect(html).toContain("[my bank](");
    expect(html).toContain('<a href="https://evil.example/login"');
    expect(html).toContain(">https://evil.example/login</a>)");
    expect(html).not.toContain(">my bank</a>");
    expect(html).toContain('href="https://ok.example/"');

    const spoofed = render("[https://good.example](https://evil.example)");
    expect(spoofed).toContain('<a href="https://good.example/"');
    expect(spoofed).toContain(">https://good.example</a>](");
    expect(spoofed).toContain('<a href="https://evil.example/"');
    expect(spoofed).toContain(">https://evil.example</a>)");

    const named = render("[a good site](https://evil.example)");
    expect(named).toContain(">https://evil.example</a>)");
    expect(named).not.toContain(">a good site</a>");
  });

  it("shows references and their definitions as written", () => {
    const html = render("see [the docs][d]\n\n[d]: https://evil.example/d");
    expect(html).toContain("see [the docs][d]");
    expect(html).toContain("[d]: ");
    expect(html).toContain('href="https://evil.example/d"');
    expect(html).not.toContain(">the docs</a>");
  });

  it("keeps markup outside a literal link, and tags and spoilers inside it", () => {
    const html = render("**bold** [||secret||](https://x.example) _it_");
    expect(html).toContain("<strong>bold</strong>");
    expect(html).toContain("<em>it</em>");
    expect(html).toContain('role="button"');
    expect(html).toContain('href="https://x.example/"');
  });

  it("hides what follows markers that hold nothing or only blank text", () => {
    const hidden = (content: string) =>
      Array.from(
        render(content).matchAll(/<span inert="" class="spoiler-content">(.*?)<\/span>/g),
        (match) => match[1],
      );
    expect(hidden("||||secret||")).toEqual(["secret"]);
    expect(render("||||secret||")).toContain("<p>||<span");
    expect(hidden("|| || then ||real||")).toEqual(["real"]);
    expect(render("|| || then ||real||")).toContain("<p>|| || then <span");
    expect(hidden("|| || ||\t|| >!!< >!one!< ||two||")).toEqual(["one", "two"]);
    // The first opener still closes at the nearest closer, and blank markers hide nothing.
    expect(hidden("|||a|||")).toEqual(["|a"]);
    expect(hidden("|| || and >! !<")).toEqual([]);
  });

  it("reads no marker in a character written with a backslash or as a reference", () => {
    const spoilers = (content: string) => (render(content).match(/role="button"/g) ?? []).length;
    expect(render("\\|\\|shown\\|\\|")).toBe('<div class="message-body"><p>||shown||</p></div>');
    expect(render("&#124;&vert;shown|&#x7c;")).toBe(
      '<div class="message-body"><p>||shown||</p></div>',
    );
    for (const shown of [
      "\\|\\|a|| b",
      "||a\\|\\| b",
      "|\\|a|\\|",
      "\\>!a!< b",
      "x >\\!a!< b",
      "x >!a\\!< b",
      "x >!a!\\< b",
      "&gt;!a!&lt;",
      "*\\|\\|a\\|\\|* https://example.org",
    ]) {
      expect(spoilers(shown), shown).toBe(0);
    }
    // A plain marker beside an escaped one still pairs with another plain one.
    expect(render("||a\\|\\| b|| c")).toContain(
      '<span inert="" class="spoiler-content">a|| b</span>',
    );
    // A table cell can write a pipe only as `\|`, so there that spells a spoiler.
    const table = render("| a |\n|---|\n| \\|\\|x\\|\\| &#124;&#124;y&#124;&#124; \\>\\!z\\!\\< |");
    expect(table).toContain('<span inert="" class="spoiler-content">x</span>');
    expect(table).toContain("||y|| &gt;!z!&lt;");
    expect((table.match(/role="button"/g) ?? []).length).toBe(1);
  });

  it("hides spoilers in either spelling until revealed, keeping markup inside them", () => {
    const html = render("the killer is ||**the butler**|| obviously");
    expect(html).toContain('role="button"');
    expect(html).toContain('aria-label="Spoiler, activate to reveal"');
    expect(html).toContain(
      '<span inert="" class="spoiler-content"><strong>the butler</strong></span>',
    );
    expect(html).not.toContain("||");
    expect(html).toContain("the killer is ");
    expect(html).toContain(" obviously");

    const reddit = render(">!hidden!< and >!also hidden!<");
    expect(reddit).not.toContain("<blockquote");
    expect((reddit.match(/role="button"/g) ?? []).length).toBe(2);
    expect(reddit).toContain(">hidden</span>");

    for (const ending of [
      "https://aspen.example||",
      "www.example.org||",
      "https://aspen.example/a||",
    ]) {
      const linked = render(`||**bold** and ${ending} after`);
      expect(linked).toContain('role="button"');
      expect(linked).toContain("<strong>bold</strong>");
      expect(linked).toMatch(/href="https:\/\/(aspen\.example|www\.example\.org)\/(a)?"/);
      expect(linked).toContain("</a></span></span> after");
    }

    const adjacent = render("||www.example.org|| and ||https://aspen.example||");
    expect((adjacent.match(/role="button"/g) ?? []).length).toBe(2);
    expect(adjacent).toContain('href="https://www.example.org/"');
    expect(adjacent).not.toContain("||");

    expect(render("a || b")).toContain("a || b");
    expect(render("|| ||")).toContain("|| ||");
    expect(render("`||code||`")).toContain("<code>||code||</code>");
    expect(render("> a quote")).toContain("<blockquote>");
  });

  it("shows every address as text when links are off", () => {
    const html = renderToStaticMarkup(
      <Markdown
        content="[Verify your account](https://evil.example/login) or evil.example/x ![p](https://evil.example/p.png)"
        links={false}
      />,
    );
    expect(html).not.toContain("<a ");
    expect(html).not.toContain("href=");
    expect(html).toContain("Verify your account");
    expect(html).toContain("evil.example/x");
  });

  it("ignores raw HTML and unsafe schemes", () => {
    const html = render("<img src=x onerror=alert(1)> [x](javascript:alert(1))");
    expect(html).not.toContain("<img");
    expect(html).not.toContain('href="javascript:');
    expect(html).toContain("[x](javascript:alert(1))");
  });

  it("links only absolute web and mail addresses, so nothing becomes a file link", () => {
    const html = render(
      "<//attacker/share/payload.exe> [b](/etc/passwd) <file:///etc/passwd> <mailto:x@example.org>",
    );
    expect(html).not.toContain('href="//attacker');
    expect(html).not.toContain('href="file:');
    expect((html.match(/<a /g) ?? []).length).toBe(1);
    expect(html).toContain('href="mailto:x@example.org"');
  });

  it("shows pictures written into the text as written, never loading them", () => {
    const html = render("![a cat](https://tracker.example/cat.png) ![](//attacker/x.png)");
    expect(html).not.toContain("<img");
    expect(html).toContain("![a cat](");
    expect(html).toContain('href="https://tracker.example/cat.png"');
    expect(html).not.toContain('href="//attacker');
  });

  it("shows a body nesting too deeply to render as its plain text", () => {
    for (const content of [">".repeat(10000), "1. ".repeat(1400), "- ".repeat(5000)]) {
      const html = render(content);
      expect(html).not.toContain("<blockquote");
      expect(html).not.toContain("<li");
      expect(html).toContain(content.trim().slice(0, 40).replaceAll(">", "&gt;"));
    }
    // Nesting built by indenting is caught once parsed.
    const indented = Array.from({ length: 40 }, (_, i) => `${"  ".repeat(i)}- a`).join("\n");
    expect(render(indented)).not.toContain("<li");
    // Nesting a person writes is drawn as Markdown.
    expect(render("> > > quoted\n\n- a\n  - b\n    - c")).toContain("<blockquote>");
    expect((render("- a\n  - b\n    - c").match(/<li>/g) ?? []).length).toBe(3);
  });

  it("draws a table's rows as written, and a table too large to draw as its source", () => {
    const small = render("| a | b | c |\n| - | :-: | - |\n| 1 |\n| 1 | 2 | 3 |");
    expect(small).toContain("<th>a</th>");
    expect(small).toContain('<th style="text-align:center">b</th>');
    expect(small).toContain("<tr><td>1</td></tr>");
    expect((small.match(/<td/g) ?? []).length).toBe(4);

    // A wide header over many short rows would otherwise be padded to millions of cells.
    const wide = "a|".repeat(1600) + "\n" + "-|".repeat(1600) + "\n" + "a\n".repeat(1690);
    const wideHtml = render(wide);
    expect(wideHtml).not.toContain("<table");
    expect(wideHtml).toContain("<pre><code>a|a|");

    const row = "|" + " a |".repeat(10) + "\n";
    const big = row + "|" + " - |".repeat(10) + "\n" + row.repeat(500);
    expect(render(big)).not.toContain("<table");
    expect(render(row + "|" + " - |".repeat(10) + "\n" + row.repeat(400))).toContain("<table");
  });
});
