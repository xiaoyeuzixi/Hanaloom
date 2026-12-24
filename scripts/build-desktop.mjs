import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { checkInstallerSources } from "./release-content.mjs";

const workspace = resolve(import.meta.dirname, "..");
const args = process.argv.slice(2);
const checkOnly = args[0] === "--check-release-version";
const signed = args[0] === "--signed-installer";
const installer = signed || args[0] === "--installer";
const macInstaller = installer && !signed && process.platform === "darwin";
const updateTarget = "x86_64-pc-windows-msvc";
const releaseAssets = "https://github.com/xiaoyeuzixi/Hanaloom/releases/download";

function checkReleaseVersion() {
  const json = (file) => JSON.parse(readFileSync(join(workspace, file), "utf8"));
  const version = json("package.json").version;
  const lock = json("package-lock.json");
  const tauri = json("app/src-tauri/tauri.conf.json");
  const cargo = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--offline", "--locked", "--no-deps", "--format-version", "1"],
      {
        cwd: workspace,
        encoding: "utf8",
        windowsHide: true,
      },
    ),
  );
  const rust = cargo.packages.find((item) => item.name === "hanaloom-desktop");
  const sources = [
    ["package-lock.json", lock.version],
    ["package-lock.json 应用入口", lock.packages?.[""]?.version],
    ["Tauri", tauri.version],
    ["hanaloom-desktop", rust?.version],
  ];
  const differences = sources.filter(([, value]) => value !== version);
  if (!version || differences.length) {
    const details = differences.map(([file, value]) => `${file}=${value ?? "缺失"}`).join("，");
    throw new Error(`发布版本不一致（package.json=${version ?? "缺失"}，${details}）。`);
  }
  console.log(`发布版本一致：${version}`);
  return { version, productName: tauri.productName, targetDirectory: cargo.target_directory };
}

const release = checkOnly || installer ? checkReleaseVersion() : null;
if (checkOnly) process.exit(0);
if (installer) checkInstallerSources(workspace);

const roots = new Map([
  [homedir(), "/user"],
  [workspace, "/workspace"],
]);
for (const [variable, label] of [
  ["CARGO_HOME", "/cargo"],
  ["CARGO_TARGET_DIR", "/target"],
]) {
  if (!process.env[variable]) continue;
  const directory = resolve(workspace, process.env[variable]);
  process.env[variable] = directory;
  roots.set(directory, label);
}

// Cargo 用单元分隔符传递完整参数，带空格的目录也能作为一个参数交给 rustc。
const separator = "\u001f";
const rustFlags =
  process.env.CARGO_ENCODED_RUSTFLAGS?.split(separator) ??
  process.env.RUSTFLAGS?.split(/\s+/) ??
  [];
const mappings = [...roots].sort(([a], [b]) => a.length - b.length);
for (const [directory, label] of mappings) {
  for (const spelling of new Set([directory, directory.replaceAll("\\", "/")])) {
    rustFlags.push(`--remap-path-prefix=${spelling}=${label}`);
  }
}
process.env.CARGO_ENCODED_RUSTFLAGS = rustFlags.filter(Boolean).join(separator);

if (process.platform === "win32") {
  // 原生依赖的断言也会嵌入源路径，MSVC 需要自己的映射参数。
  const clFlags = mappings.map(([directory, label]) => `"/pathmap:${directory}=${label}"`);
  process.env._CL_ = [process.env._CL_, "/experimental:deterministic", ...clFlags]
    .filter(Boolean)
    .join(" ");
}

if (installer) {
  args.shift();
  if (!macInstaller && process.platform !== "win32")
    throw new Error("请在 Windows 上构建 NSIS 安装包。");
}
const publicKey = process.env.HANALOOM_UPDATE_PUBLIC_KEY?.trim();
let notes;
if (signed) {
  if (!publicKey || !process.env.TAURI_SIGNING_PRIVATE_KEY) {
    throw new Error("需要提供更新公钥与 Tauri 签名凭据。");
  }
  if (args.length) throw new Error("签名构建按已核对的源码配置生成 Windows x64 安装包。");
  if (process.env.HANALOOM_UPDATE_NOTES_FILE) {
    notes = readFileSync(process.env.HANALOOM_UPDATE_NOTES_FILE, "utf8").trim();
    if (Buffer.byteLength(notes) > 24 * 1024) throw new Error("更新说明超过 24 KiB。");
  }
}
// 更新清单和安装后的离线说明使用同一份已审核的文字。
process.env.HANALOOM_BUNDLED_NOTES = notes ?? "";
const bundle = macInstaller
  ? [
      "--config",
      JSON.stringify({
        bundle: {
          active: true,
          icon: ["icons/icon.png"],
          macOS: { signingIdentity: process.env.APPLE_SIGNING_IDENTITY || "-" },
        },
      }),
      "--bundles",
      "app",
    ]
  : installer
    ? [
        "--config",
        JSON.stringify({
          bundle: {
            active: true,
            icon: ["icons/icon.ico"],
            createUpdaterArtifacts: signed,
            windows: {
              nsis: { installMode: "currentUser", installerHooks: "nsis/uninstall.nsh" },
            },
          },
          ...(signed
            ? { plugins: { updater: { pubkey: publicKey, requireSignedVersion: true } } }
            : {}),
        }),
        "--bundles",
        "nsis",
        ...(signed ? ["--target", updateTarget] : ["--no-sign"]),
      ]
    : ["--no-bundle"];

process.chdir(join(workspace, "app"));
const { run } = await import("@tauri-apps/cli");
await run(["build", ...bundle, ...args], installer ? "npm run build:installer" : "npm run build");
if (signed) writeUpdateAssets(release);

function writeUpdateAssets({ version, productName, targetDirectory }) {
  const nsis = join(targetDirectory, updateTarget, "release", "bundle", "nsis");
  const original = join(nsis, `${productName}_${version}_x64-setup.exe`);
  const signature = readFileSync(`${original}.sig`, "utf8").trim();
  if (!signature) throw new Error("缺少安装包的更新签名。");
  // 发布页资产使用无空格文件名，清单地址和上传文件名保持一致。
  const name = `${productName.replace(/\s+/g, "-")}_${version}_x64-setup.exe`;
  const directory = join(nsis, "release-assets", version);
  const latest = {
    version,
    ...(notes ? { notes } : {}),
    platforms: {
      "windows-x86_64-nsis": {
        signature,
        url: `${releaseAssets}/v${version}/${name}`,
      },
    },
  };
  mkdirSync(directory, { recursive: true });
  copyFileSync(original, join(directory, name));
  writeFileSync(join(directory, `${name}.sig`), `${signature}\n`, "utf8");
  const hash = createHash("sha256").update(readFileSync(original)).digest("hex");
  writeFileSync(join(directory, "SHA256SUMS.txt"), `${hash}  ${name}\n`, "utf8");
  writeFileSync(join(directory, "latest.json"), `${JSON.stringify(latest, null, 2)}\n`, "utf8");
  console.log(`签名更新资产已生成到 ${directory}`);
}
