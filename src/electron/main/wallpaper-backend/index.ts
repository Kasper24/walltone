import { RuntimeWallpaperBackend } from "./runtime.js";
import type { WallpaperBackend } from "./types.js";

const getWallpaperBackend = (): WallpaperBackend => {
  return new RuntimeWallpaperBackend();
};

export { getWallpaperBackend };
export type * from "./types.js";
