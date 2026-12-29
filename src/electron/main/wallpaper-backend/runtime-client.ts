import fs from "fs";
import net from "net";
import os from "os";
import path from "path";
import { randomUUID } from "crypto";
import { spawn } from "child_process";
import { app } from "electron";
import { logger } from "@electron/main/lib/logger.js";

type ResponseMessage = {
  id: string;
  ok: boolean;
  error?: string | null;
  result?: unknown;
};

const START_TIMEOUT_MS = 10_000;
const RETRY_DELAY_MS = 25;

const stateDir = () => {
  if (process.platform === "darwin") {
    return path.join(os.homedir(), "Library", "Application Support", "walltone");
  }
  return path.join(
    process.env.XDG_STATE_HOME || path.join(os.homedir(), ".local", "state"),
    "walltone"
  );
};

// Has to match `walltone-protocol/src/paths.rs`.
const socketPath = () => {
  if (process.env.WALLTONE_SOCKET) return process.env.WALLTONE_SOCKET;
  if (process.platform === "win32") {
    return `\\\\.\\pipe\\walltone-${process.env.USERNAME || "user"}`;
  }
  const runtimeDir = process.platform === "linux" ? process.env.XDG_RUNTIME_DIR : undefined;
  return path.join(runtimeDir || stateDir(), "walltone.sock");
};

const connect = () =>
  new Promise<net.Socket>((resolve, reject) => {
    const socket = net.createConnection(socketPath());
    socket.once("connect", () => {
      socket.off("error", reject);
      resolve(socket);
    });
    socket.once("error", reject);
  });

/** Where the package put the daemon, a local build of it, or whatever is installed. */
const findRuntime = () => {
  if (process.env.WALLTONE_RUNTIME_BIN) return process.env.WALLTONE_RUNTIME_BIN;
  const name = process.platform === "win32" ? "walltone-runtime.exe" : "walltone-runtime";
  const candidates = app.isPackaged
    ? [path.join(process.resourcesPath, name)]
    : ["release", "debug"].map((profile) => path.join(app.getAppPath(), "target", profile, name));
  return candidates.find((candidate) => fs.existsSync(candidate)) ?? name;
};

/**
 * Talks to the `walltone-runtime` daemon, which owns the wallpapers and keeps
 * running after this app exits.
 */
class RuntimeClient {
  private starting: Promise<void> | null = null;

  /** Starts the daemon first if it is not running. */
  async request<T = unknown>(method: string, payload: Record<string, unknown> = {}): Promise<T> {
    let socket: net.Socket;
    try {
      socket = await connect();
    } catch {
      this.starting ??= this.start().finally(() => (this.starting = null));
      await this.starting;
      socket = await connect();
    }
    return await this.send<T>(socket, method, payload);
  }

  /** Returns undefined if the daemon is not running. */
  async requestIfRunning<T = unknown>(
    method: string,
    payload: Record<string, unknown> = {}
  ): Promise<T | undefined> {
    let socket: net.Socket;
    try {
      socket = await connect();
    } catch {
      return undefined;
    }
    return await this.send<T>(socket, method, payload);
  }

  private send<T>(socket: net.Socket, method: string, payload: Record<string, unknown>) {
    const id = randomUUID();

    return new Promise<T>((resolve, reject) => {
      let buffer = "";
      socket.setEncoding("utf8");

      socket.on("data", (chunk: string) => {
        buffer += chunk;
        const end = buffer.indexOf("\n");
        if (end === -1) return;

        try {
          const response = JSON.parse(buffer.slice(0, end)) as ResponseMessage;
          if (response.ok) resolve(response.result as T);
          else reject(new Error(response.error || "walltone-runtime request failed"));
        } catch (error) {
          reject(error);
        }
        socket.end();
      });
      socket.on("error", reject);
      // Does nothing if there has been an answer.
      socket.on("close", () => reject(new Error("walltone-runtime closed the connection")));

      socket.write(`${JSON.stringify({ id, method, ...payload })}\n`);
    });
  }

  private async start() {
    const binary = findRuntime();
    logger.info({ binary }, "Starting the wallpaper daemon");

    // Detached, so that closing this app does not take the wallpaper with it.
    const child = spawn(binary, ["daemon"], { detached: true, stdio: "ignore" });
    let failure: string | undefined;
    child.once("error", (error) => (failure = error.message));
    child.once("exit", (code, signal) => (failure = `it exited (code=${code}, signal=${signal})`));
    child.unref();

    const deadline = Date.now() + START_TIMEOUT_MS;
    while (true) {
      try {
        (await connect()).end();
        return;
      } catch {
        if (failure) throw new Error(`Could not start walltone-runtime: ${failure}`);
        if (Date.now() > deadline) throw new Error("walltone-runtime did not start in time");
        await new Promise((resolve) => setTimeout(resolve, RETRY_DELAY_MS));
      }
    }
  }
}

const runtimeClient = new RuntimeClient();

export { runtimeClient };
