import React from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import AppDialog from "./AppDialog";
import "./styles.css";
import "./polish.css";
createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
    <AppDialog />
  </React.StrictMode>,
);
