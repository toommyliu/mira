import type { APIRoute } from "astro";

import { url, versions } from "../version.ts";

export const GET: APIRoute = ({ site }) => {
  if (site === undefined) throw new Error("astro.config.ts needs a site to write absolute links");
  const hidden = versions.filter((version) => version.base !== "/");
  const rules = ["User-agent: *", ...hidden.map((version) => `Disallow: ${version.base}`)];
  const lines = [
    ...(hidden.length > 0 ? rules : []),
    `Sitemap: ${new URL(url("/sitemap.xml"), site).href}`,
  ];
  return new Response(`${lines.join("\n")}\n`, {
    headers: { "content-type": "text/plain; charset=utf-8" },
  });
};
