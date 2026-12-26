---
title: Script packages
order: 3
---

A script package is a GitHub repository (or a folder inside one) containing at least one runnable Mira script under `scripts/`, along with optional shared TypeScript/JavaScript helpers.

## Install a package

1. In **Scripts**, click **Install package**.
2. Paste a GitHub repository or folder URL into **GitHub link** (use a branch URL like `github.com/owner/repo/tree/dev` to install from a non-default branch).
3. Click **Install**.

Installed packages live in `~/Mira/packages`, except Skua in `~/Mira/skua/Scripts` and UltrasLW in `~/Mira/skua/UltrasLW`. They are checked for updates alongside Mira itself. Mira will ask before overwriting any local edits.

## Recommended packages

You can install built-in recommendations directly from **Recommended**:

- [`@mira/dailies`](/reference/packages/dailies/) runs Elders' Blood and Wheel of Doom.
- [Skua](/docs/scripting/skua/setup/) adds C# script support.
- [UltrasLW](/docs/scripting/skua/setup/#install-ultraslw) adds army scripts for ultra bosses and dungeons. Mira recommends it once Skua is installed.

## Package structure

Mira recognizes a repository or folder as a package by its `package.json`. A typical layout looks like this:

```text
my-scripts/
  package.json
  index.ts        # optional entry point for shared helpers ("main")
  scripts/        # runnable scripts shown in Scripts
    farm.ts
```

Any `.ts`, `.mts`, `.js`, or `.mjs` file inside `scripts/` appears as a runnable script in **Scripts**. Supporting modules can live anywhere inside the package folder and be imported relatively, or exported through `main` for other scripts to use.

### `package.json`

Include a `name` and a `mira` object (even if empty) so Mira treats the folder as a script package:

```json
{
  "name": "my-scripts",
  "version": "1.0.0",
  "description": "Shared farming helpers and scripts.",
  "main": "index.ts",
  "mira": { "requires": "0.2.0" }
}
```

| Field           | Required | Purpose                                                            |
| --------------- | -------- | ------------------------------------------------------------------ |
| `name`          | Yes      | Display name and import specifier for the package.                 |
| `mira`          | Yes      | Marks the folder as a Mira package.                                |
| `mira.requires` | No       | Minimum Mira version (such as `"0.2.0"`).                          |
| `version`       | No       | Package version string.                                            |
| `description`   | No       | Short description shown in **Scripts**.                            |
| `main`          | No       | Entry file inside the package exported to other scripts by `name`. |

Once a package with `main` is installed, any script can import from it by package name:

```ts
import { hunt } from "my-scripts";
```
