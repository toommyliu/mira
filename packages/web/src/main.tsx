import { render } from "@solidjs/web";

import { App } from "./App.tsx";
import "./styles.css";

const root = document.getElementById("app");
if (root === null) throw new Error("#app is missing from index.html");
render(() => <App />, root);
