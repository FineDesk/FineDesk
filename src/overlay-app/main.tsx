import React from "react";
import ReactDOM from "react-dom/client";
import "../shared/styles.css";
import OverlayBar from "./OverlayBar";

ReactDOM.createRoot(document.getElementById("overlay-root")!).render(
  <React.StrictMode>
    <OverlayBar />
  </React.StrictMode>,
);
