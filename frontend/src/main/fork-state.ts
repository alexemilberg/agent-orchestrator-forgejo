// forgejo: imported first in main.ts, so a fork build's state overrides are in
// place before any module reads AO_DATA_DIR, AO_RUN_FILE or AO_PORT (main.ts
// resolves its data directory at module load). See fork-build.ts.
import os from "node:os";
import { applyForkStateDefaults, isForkBuild } from "./fork-build";

if (isForkBuild()) applyForkStateDefaults(process.env, os.homedir());
