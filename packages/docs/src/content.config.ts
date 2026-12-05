import { join } from "node:path";

import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";

import { source } from "./version.ts";

export const collections = {
  docs: defineCollection({
    loader: glob({
      pattern: "**/*.{md,mdx}",
      base: join(source, "packages", "docs", "src", "content", "docs"),
    }),
    schema: z.object({
      title: z.string(),
      description: z.string().optional(),
      order: z.number().default(0),
      contentsDepth: z.union([z.literal(2), z.literal(3)]).default(3),
    }),
  }),
};
