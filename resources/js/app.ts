import "./design-system/theme/tokens.css";
import "./design-system/theme/components.css";
import "./design-system/custom/status-badge/status-badge.css";
import "./design-system/custom/theme-toggle/theme-toggle.css";
import "../css/app.css";
import { createInertiaApp, router } from "@inertiajs/svelte";

void createInertiaApp({
  serverHead: true,
  progress: {
    color: "var(--accent)",
  },
});

if (import.meta.env.DEV && typeof document !== "undefined") {
  document.addEventListener("laravel:restarted", (event) => {
    event.preventDefault();
    router.reload();
  });
}
