import assert from "node:assert/strict";
import { test } from "node:test";

import { crateNotices, render, stdNotice, vendoredNotices } from "./licenses.ts";

const registry = "registry+https://github.com/rust-lang/crates.io-index";
const regex = { name: "regex", version: "1.12.2", source: registry };
const mira = { name: "mira", version: "0.1.0", source: null };

test("lists third-party crates including local patches and leaves out Mira's own crates", () => {
  const apple = { name: "gpui_platform_apple", version: "0.3.0", source: null };
  const ui = { name: "mira-ui", version: "0.1.0", source: null };
  const report = {
    licenses: [
      {
        name: "MIT License",
        text: "Copyright (c) Someone\r\n\r\nPermission is hereby granted\r\n",
        used_by: [{ crate: regex }, { crate: mira }, { crate: ui }],
      },
      {
        name: "Apache License 2.0",
        text: "Terms and conditions\n",
        used_by: [{ crate: apple }],
      },
      {
        name: "SIL Open Font License 1.1",
        text: "Copyright Mira's own font\n",
        used_by: [{ crate: mira }],
      },
    ],
    crates: [regex, mira, ui, apple].map((pkg) => ({ package: pkg })),
  };
  assert.equal(
    render(crateNotices(report)),
    `# Third-party licenses

Mira includes the following third-party software.

## MIT License

- regex 1.12.2

\`\`\`
Copyright (c) Someone

Permission is hereby granted
\`\`\`

## Apache License 2.0

- gpui_platform_apple 0.3.0

\`\`\`
Terms and conditions
\`\`\`
`,
  );
  const unlicensed = { name: "unlicensed", version: "0.1.0", source: registry };
  assert.throws(
    () => crateNotices({ ...report, crates: [...report.crates, { package: unlicensed }] }),
    /no license for unlicensed 0\.1\.0/,
  );
});

test("keeps the copyright comments Effect vendors", () => {
  const source = `/**
 * Vendored from \`@noble/ciphers\`.
 *
 * Copyright (c) 2022 Paul Miller
 */
/** Encrypts a message. */
const a = 1
/*////////
This is a derivative work copyright (c) 2018, William P. "Mac" McMeans.
////////*/`;
  assert.deepEqual(vendoredNotices("effect/dist/Random.js", source), [
    {
      license: "Notice vendored in effect",
      users: ["effect/dist/Random.js"],
      text: "Vendored from `@noble/ciphers`.\n\nCopyright (c) 2022 Paul Miller",
    },
    {
      license: "Notice vendored in effect",
      users: ["effect/dist/Random.js"],
      text: 'This is a derivative work copyright (c) 2018, William P. "Mac" McMeans.',
    },
  ]);
});

test("turns the Rust standard library's notice page into text", () => {
  const html = `<!DOCTYPE html>
<html>
<head>
    <title>Copyright notices for The Rust Standard Library</title>
</head>
<body>

<h1>Copyright notices for The Rust Standard Library</h1>

<p>For full authorship information, see <a href="https://thanks.rust-lang.org">https://thanks.rust-lang.org</a>.</p>

<div style="border:1px solid black; padding: 5px;">
    <p>
    <b>File/Directory:</b> <code>.</code>
    </p>
    <p><b>Exceptions:</b></p>
<div style="border:1px solid black; padding: 5px;">
    <p>
    <b>File/Directory:</b> <code>library/core/src/unicode</code>
    </p>
    <p><b>License:</b> Unicode-3.0</p>
</div>
</div>

    <h3>📦 aho-corasick-1.1.4</h3>
    <p><b>Authors:</b> Andrew Gallant &#60;jamslam@gmail.com&#62;</p>
        <p><b>Notices:</b>
            <details>
                <summary><code>LICENSE-APACHE</code></summary>
                <pre>
                              Apache License

   &#34;License&#34; shall mean
                </pre>
            </details>
        </p>
</body>
</html>`;
  assert.deepEqual(stdNotice(html), {
    license: "Rust standard library",
    users: ["std"],
    text: `Copyright notices for The Rust Standard Library

For full authorship information, see https://thanks.rust-lang.org.

  File/Directory: .

  Exceptions:

    File/Directory: library/core/src/unicode

    License: Unicode-3.0

📦 aho-corasick-1.1.4

Authors: Andrew Gallant <jamslam@gmail.com>

Notices:
LICENSE-APACHE

                              Apache License

   "License" shall mean`,
  });
  assert.throws(() => stdNotice("<html></html>"), /no <body>/);
});
