import { lazy, StrictMode, Suspense } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geist";
import "@fontsource-variable/geist-mono";
import "@fontsource/pixelify-sans/500.css";
import "./styles/tokens.css";
import "./ui/ui.css";
import "./index.css";
import App from "./App";
import { ConfirmProvider, ToastProvider } from "./ui";

// The component gallery (#/ui), for working on the UI; not linked from the app.
const Gallery = lazy(() => import("./ui/Gallery"));

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ToastProvider>
      <ConfirmProvider>
        {location.hash === "#/ui" ? <Suspense><Gallery /></Suspense> : <App />}
      </ConfirmProvider>
    </ToastProvider>
  </StrictMode>,
);
