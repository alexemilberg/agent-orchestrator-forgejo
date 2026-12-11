import { getBridge } from "./bridge";
import { startTheme } from "./lib/theme";

// The first import in main.tsx, ahead of styles.css, so <html> carries the
// stored theme before any token paints (no flash of the default theme).
startTheme((theme) => void getBridge().setWindowTheme(theme).catch(() => undefined));
