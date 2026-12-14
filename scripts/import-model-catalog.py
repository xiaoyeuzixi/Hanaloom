"""从固定版本的 Models.dev 档案导入 2026 年发布的对话模型。"""

import argparse
import json
import re
import tarfile
import tomllib
from collections import Counter
from datetime import date
from pathlib import Path, PurePosixPath


ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / "catalog/model-presets.json"
LICENSE = ROOT / "app/public/licenses/model-catalog/models-dev-MIT.txt"
PROTOCOLS = ["openAiChat", "openAiResponses", "anthropic", "gemini"]
UPSTREAM = "https://github.com/anomalyco/models.dev"


def eligible_release(value, checked):
    # 部分来源只精确到月。比较时取该月起点，目录保留来源精度。
    if not isinstance(value, str) or not re.fullmatch(r"2026-[0-9]{2}(-[0-9]{2})?", value):
        return False
    try:
        return date.fromisoformat(value + "-01" if len(value) == 7 else value) <= checked
    except ValueError:
        return False


def read_archive(path):
    entries = {}
    with tarfile.open(path) as archive:
        base = archive.getmembers()[0].name
        commit = base.removeprefix("models.dev-")
        if not re.fullmatch(r"[0-9a-f]{40}", commit):
            raise ValueError("请使用包含完整 Git 提交号的 Models.dev 档案。")
        license_text = archive.extractfile(f"{base}/LICENSE").read().decode("utf8")
        for member in archive:
            parts = PurePosixPath(member.name).parts
            if not member.isfile() or len(parts) != 4 or parts[1] != "models":
                continue
            model_file = PurePosixPath(parts[3])
            if model_file.suffix != ".toml" or not re.fullmatch(r"[A-Za-z0-9_.-]+", model_file.stem):
                continue
            model = tomllib.loads(archive.extractfile(member).read().decode("utf8"))
            context = model.get("limit", {}).get("context")
            modalities = model.get("modalities", {})
            if (
                type(context) is int
                and 1024 <= context <= 100_000_000
                and "text" in modalities.get("input", [])
                and "text" in modalities.get("output", [])
            ):
                entries[(parts[2], model_file.stem)] = (
                    context,
                    f"{UPSTREAM}/blob/{commit}/{'/'.join(parts[1:])}",
                    model.get("release_date"),
                )
    return entries, license_text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("version", help="形如 2026-12-10.1")
    args = parser.parse_args()
    checked = date.fromisoformat(args.version.split(".")[0])
    entries, license_text = read_archive(args.archive)
    package = json.loads(CATALOG.read_text("utf8"))
    # 先对完整来源判重，不能因为同名旧模型被排除就把另一个型号当成唯一匹配。
    by_name = Counter(model.casefold() for _, model in entries)
    eligible = {
        model: data for (_, model), data in entries.items()
        if by_name[model.casefold()] == 1 and eligible_release(data[2], checked)
    }
    curated = [
        p for p in package["presets"]
        if p["id"] in eligible and (p["efforts"] or not p.get("contextCatalogUrl"))
    ]
    reserved = {
        name.casefold()
        for p in curated
        for name in [*p["models"], *p.get("officialAliases", []), *p.get("hints", [])]
    }
    for preset in curated:
        context, source, released = eligible[preset["id"]]
        preset["releaseDate"] = released
        if not preset.get("contextWindow") or preset.get("contextCatalogUrl"):
            preset["contextWindow"], preset["contextCatalogUrl"] = context, source
            preset["checkedAt"] = checked.isoformat()
    presets = list(curated)
    for model in sorted(eligible, key=str.casefold):
        if model.casefold() in reserved:
            continue
        context, source, released = eligible[model]
        presets.append({
            "id": model,
            "models": [model],
            "protocols": PROTOCOLS,
            "efforts": [],
            "sourceUrl": "https://models.dev/",
            "checkedAt": checked.isoformat(),
            "releaseDate": released,
            "contextWindow": context,
            "contextCatalogUrl": source,
        })
    payload = json.dumps(
        {"schema": package["schema"], "version": args.version, "presets": presets},
        ensure_ascii=False,
        indent=2,
    ) + "\n"
    if not presets:
        raise ValueError("档案里没有可核实的 2026 年对话模型，已保留当前目录。")
    if len(payload.encode("utf8")) > 512 * 1024:
        raise ValueError("生成目录超过模型预设包的大小限制。")
    CATALOG.write_text(payload, encoding="utf8", newline="\n")
    LICENSE.parent.mkdir(parents=True, exist_ok=True)
    LICENSE.write_text(license_text.strip() + "\n", encoding="utf8", newline="\n")
    print(f"{len(curated)} 条核对项，{len(presets) - len(curated)} 条目录补充，共 {len(presets)} 条。")


if __name__ == "__main__":
    main()
