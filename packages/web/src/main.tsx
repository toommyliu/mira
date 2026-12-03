import { render } from "@solidjs/web";

import "./styles.css";

const root = document.getElementById("app");
if (root === null) throw new Error("#app is missing from index.html");
render(() => <main>Mira</main>, root);
