import { Navigate, Route, Routes } from "react-router-dom";
import { AppProvider } from "./AppContext";
import { Layout } from "./components/Layout";
import { Agents } from "./pages/Agents";
import { Documents } from "./pages/Documents";
import { Findings } from "./pages/Findings";
import { Interposer } from "./pages/Interposer";
import { Knowledge } from "./pages/Knowledge";
import { Overview } from "./pages/Overview";
import { Ratings } from "./pages/Ratings";
import { Runs } from "./pages/Runs";
import { Settings } from "./pages/Settings";
import { Surfaces } from "./pages/Surfaces";

export function App() {
  return (
    <AppProvider>
      <Routes>
        <Route element={<Layout />}>
          <Route index element={<Overview />} />
          <Route path="runs" element={<Runs />} />
          <Route path="surfaces" element={<Surfaces />} />
          <Route path="agents" element={<Agents />} />
          <Route path="findings" element={<Findings />} />
          <Route path="ratings" element={<Ratings />} />
          <Route path="documents" element={<Documents />} />
          <Route path="knowledge" element={<Knowledge />} />
          <Route path="interposer" element={<Interposer />} />
          <Route path="settings" element={<Settings />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
    </AppProvider>
  );
}
