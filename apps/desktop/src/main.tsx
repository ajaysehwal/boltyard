import { isTauri } from "@tauri-apps/api/core";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { UpdateNotice } from "./components/UpdateNotice";
import { PreferencesProvider } from "./preferences";
import { ToastProvider } from "./store";
import "./styles.css";

if (import.meta.env.DEV && !isTauri()) await import("./mock");

// Failures here are local and final, so retrying only delays the message.
const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={client}>
      <PreferencesProvider>
        <ToastProvider notice={<UpdateNotice />}>
          <App />
        </ToastProvider>
      </PreferencesProvider>
    </QueryClientProvider>
  </StrictMode>,
);
