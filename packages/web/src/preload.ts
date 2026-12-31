// Importing SESSION from api.ts would make this hint wait for the app bundle.
function paired() {
  if (location.pathname === "/pair" || document.getElementById("app")?.hasChildNodes())
    return false;
  try {
    const saved: unknown = JSON.parse(localStorage.getItem("mira.session") ?? "null");
    return (
      typeof saved === "object" &&
      saved !== null &&
      "token" in saved &&
      typeof saved.token === "string"
    );
  } catch {
    return false;
  }
}

if (paired()) {
  const shell = document.querySelector<HTMLScriptElement>("script[data-shell]")?.dataset.shell;
  for (const href of shell?.split(" ") ?? []) {
    const link = document.createElement("link");
    link.rel = "modulepreload";
    link.crossOrigin = "";
    link.href = href;
    document.head.append(link);
  }
}
