---
title: Script packages
order: 3
---

Install scripts and shared code from GitHub.

## Install a package

1. In **Scripts**, select **Install package**.
2. Paste a repository or folder URL into **GitHub link**.
3. Select **Install**.

A repository URL installs from its default branch. To install from another branch, switch to it on GitHub and paste that URL, such as `github.com/owner/repo/tree/dev`. To change an installed package's branch, uninstall it first.

Find installed packages under **Packages** in **Scripts**. Mira stores them in `~/Mira/packages`, except for Skua, which lives in `~/Mira/skua/Scripts`.

## Update a package

Mira checks for package updates alongside app updates. It asks before overwriting local edits.

## Recommended packages

Choose a package under **Recommended**.

- [`@mira/dailies`](/reference/packages/dailies/) runs Elders' Blood and Wheel of Doom.
- [Skua](/docs/scripting/skua/setup/) adds community scripts and shared helpers. Mira already includes C# support.

## Create a package

Put scripts in `scripts/`. Add a `package.json` with a `name` and a `mira` object. Set `mira.requires` if the package needs a minimum Mira version.

```json
{
  "name": "my-scripts",
  "main": "index.ts",
  "mira": { "requires": "0.2.0" }
}
```

## Share code from a package

Point `main` to the file that exports your helpers. For example, export `hunt` from `index.ts`. Once installed, any script can import it by package name.

```ts
import { hunt } from "my-scripts";
```
