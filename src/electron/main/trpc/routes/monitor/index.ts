import { publicProcedure, router } from "@electron/main/trpc/index.js";
import { runtimeClient } from "@electron/main/wallpaper-backend/runtime-client.js";
import type { RuntimeOutput } from "@electron/main/wallpaper-backend/runtime-protocol.js";
import { logger } from "@electron/main/lib/logger.js";
import { screen } from "electron";

export type Monitor = {
  id: string;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
};

export const monitorRouter = router({
  search: publicProcedure.query(async () => {
    // Whoever draws the wallpapers has to recognise these, and Electron's own
    // names are only numbers on Wayland.
    const outputs = await runtimeClient.request<RuntimeOutput[]>("outputs").catch((error) => {
      logger.warn({ error }, "Could not ask the wallpaper daemon for the monitors");
      return [];
    });
    if (outputs.length) {
      return outputs.map(
        (output): Monitor => ({
          id: output.id,
          name: output.description,
          x: output.x,
          y: output.y,
          width: output.pixel_width,
          height: output.pixel_height,
          scale: output.scale,
        })
      );
    }

    const displays = screen.getAllDisplays();
    const monitors: Monitor[] = displays.map((display) => {
      const idMatch = display.label.match(/\(([^)]+)\)$|-\s*([A-Za-z]+-\d+)$/);
      const parsedId = idMatch?.[1] || idMatch?.[2] || "";
      const name = display.label.replace(/\s*\(([^)]+)\)$|\s*-\s*[A-Za-z]+-\d+$/, "").trim();
      const id = parsedId || String(display.id);

      return {
        id,
        name,
        x: display.bounds.x,
        y: display.bounds.y,
        width: display.size.width * display.scaleFactor,
        height: display.size.height * display.scaleFactor,
        scale: display.scaleFactor,
      };
    });
    return monitors;
  }),
});
