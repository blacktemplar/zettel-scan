#!/usr/bin/env bash
# Downloads PaddleOCR's PP-OCRv5 models (mobile text detection, Latin text recognition) that
# `zettel-scan-cli ocr` and `scan` need from PaddleX, converts them to ONNX with paddle2onnx (run
# through uv, which must be installed) and extracts the recognition model's alphabet, into the
# directory given, else the CLI's default: $XDG_CACHE_HOME/zettel-scan/paddle, else
# ~/.cache/zettel-scan/paddle. Files already there are kept.
set -euo pipefail

base=https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0
dir=${1:-${XDG_CACHE_HOME:-$HOME/.cache}/zettel-scan/paddle}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# paddle2onnx needs paddlepaddle, which has wheels for this Python.
python=3.12

# Downloads the PaddleX model $1 and unpacks it into $work.
download() {
    # The host is slow and drops connections: retry, resuming the download.
    curl --fail --location --silent --show-error --retry 10 --retry-all-errors --continue-at - \
        --output "$work/$1.tar" "$base/$1_infer.tar"
    tar -xf "$work/$1.tar" -C "$work"
}

# Converts the PaddleX model $1 to the ONNX file $dir/$2.
convert() {
    if [[ -s $dir/$2 ]]; then
        echo "$dir/$2: already there"
        return
    fi
    [[ -d $work/$1_infer ]] || download "$1"
    # Into a temporary file first, so that an interrupted conversion leaves no partial model.
    uvx --quiet --python "$python" --from paddle2onnx \
        --with paddlepaddle --with packaging --with setuptools \
        paddle2onnx --model_dir "$work/$1_infer" --model_filename inference.json \
        --params_filename inference.pdiparams --save_file "$dir/$2.part" --opset_version 14
    mv "$dir/$2.part" "$dir/$2"
    echo "$dir/$2: converted"
}

# Writes the alphabet of the recognition model $1, one character per line, to $dir/$2.
alphabet() {
    if [[ -s $dir/$2 ]]; then
        echo "$dir/$2: already there"
        return
    fi
    [[ -d $work/$1_infer ]] || download "$1"
    uv run --quiet --no-project --python "$python" --with pyyaml -- python -I -c '
import sys, yaml
characters = yaml.safe_load(open(sys.argv[1]))["PostProcess"]["character_dict"]
open(sys.argv[2], "w").write("".join(f"{c}\n" for c in characters))
' "$work/$1_infer/inference.yml" "$dir/$2.part"
    mv "$dir/$2.part" "$dir/$2"
    echo "$dir/$2: extracted"
}

mkdir -p "$dir"
convert PP-OCRv5_mobile_det text-detection.onnx
convert latin_PP-OCRv5_mobile_rec text-recognition.onnx
alphabet latin_PP-OCRv5_mobile_rec text-recognition.txt
