#!/usr/bin/env bash
# Downloads the ocrs models (text detection and recognition, ONNX) that `zettel-scan-cli ocr` and
# `scan` need, into the directory given, else the CLI's default:
# $XDG_CACHE_HOME/zettel-scan/ocrs, else ~/.cache/zettel-scan/ocrs. Models already there are kept.
set -euo pipefail

base=https://ocrs-models.s3-accelerate.amazonaws.com
dir=${1:-${XDG_CACHE_HOME:-$HOME/.cache}/zettel-scan/ocrs}

mkdir -p "$dir"
for model in text-detection.onnx text-recognition.onnx; do
    if [[ -s $dir/$model ]]; then
        echo "$dir/$model: already there"
        continue
    fi
    # Into a temporary file first, so that an interrupted download leaves no partial model.
    curl --fail --location --show-error --output "$dir/$model.part" "$base/$model"
    mv "$dir/$model.part" "$dir/$model"
    echo "$dir/$model: downloaded"
done
