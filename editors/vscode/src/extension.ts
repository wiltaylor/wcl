import { existsSync } from "fs";
import { homedir } from "os";
import * as path from "path";
import { workspace, ExtensionContext } from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
  TransportKind,
} from "vscode-languageclient/node";

let client: LanguageClient | undefined;

/// Where `install.sh`, `install.ps1`, `cargo install` and Homebrew put the
/// binary, most likely first.
function installLocations(): string[] {
  const home = homedir();
  if (process.platform === "win32") {
    const local =
      process.env.LOCALAPPDATA ?? path.join(home, "AppData", "Local");
    return [
      path.join(local, "Programs", "wcl", "wcl.exe"),
      path.join(home, ".cargo", "bin", "wcl.exe"),
    ];
  }
  return [
    path.join(home, ".local", "bin", "wcl"),
    path.join(home, ".cargo", "bin", "wcl"),
    "/usr/local/bin/wcl",
    "/opt/homebrew/bin/wcl",
  ];
}

/// Whether `PATH` holds a `wcl` binary.
function isOnPath(): boolean {
  const name = process.platform === "win32" ? "wcl.exe" : "wcl";
  return (process.env.PATH ?? "")
    .split(path.delimiter)
    .some((dir) => dir !== "" && existsSync(path.join(dir, name)));
}

/// Resolve `wcl.serverPath` to a binary when the user has left the setting
/// at its default (`"wcl"`). The one on `PATH` wins. VS Code launched from
/// a GUI app launcher typically doesn't inherit the shell's PATH, so when
/// there is none, probe the install locations rather than fail with
/// `ENOENT`. A `wcl.serverPath` set explicitly is used as it is.
function resolveServerPath(configured: string): string {
  if (configured !== "wcl" || isOnPath()) {
    return configured;
  }
  return installLocations().find((c) => existsSync(c)) ?? configured;
}

export function activate(_context: ExtensionContext): void {
  const config = workspace.getConfiguration("wcl");
  const serverPath = resolveServerPath(config.get<string>("serverPath", "wcl"));

  // The `wcl lsp` subcommand speaks LSP over stdio.
  const serverOptions: ServerOptions = {
    run: { command: serverPath, args: ["lsp"], transport: TransportKind.stdio },
    debug: { command: serverPath, args: ["lsp"], transport: TransportKind.stdio },
  };

  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ scheme: "file", language: "wcl" }],
    initializationOptions: { root: config.get<string>("root", "") },
    synchronize: {
      fileEvents: workspace.createFileSystemWatcher("**/*.wcl"),
    },
  };

  client = new LanguageClient(
    "wcl",
    "WCL Language Server",
    serverOptions,
    clientOptions,
  );
  client.start();
}

export function deactivate(): Thenable<void> | undefined {
  return client?.stop();
}
