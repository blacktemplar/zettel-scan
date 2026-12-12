# Reading receipts with an LLM

A model reads the receipt's OCR text and answers in JSON; see `PLAN.md` §4.5 and Phase 6. Any
server speaking the OpenAI chat completions API works: llama.cpp's server, Ollama, vLLM, LM
Studio, LocalAI, or a hosted API (which receives the receipt's text, never the photo).

## Trying it with the CLI

```sh
# a photo: OCR, QR codes, the LLM's answer and the rules' result, each with its time
zettel-scan-cli scan photo.jpg --llm-model qwen3.5:4b --llm-reasoning none --llm-temperature 0

# a saved OCR result (zettel-scan-cli ocr photo.jpg > receipt.json): no OCR, quicker to iterate
zettel-scan-cli llm receipt.json --llm-model qwen3.5:4b --llm-reasoning none

# the answer recorded for `eval` (fixtures/README.md)
zettel-scan-cli llm receipt.json --llm-model qwen3.5:9b --llm-reasoning none \
  --llm-record fixtures/private/llm/receipt.qwen3.5-9b.json

# which output modes the endpoint supports
zettel-scan-cli llm-check --llm-model qwen3.5:4b
```

The endpoint defaults to Ollama on `http://localhost:11434/v1`; `--llm-url` names another. In the
dev container, Ollama on the host is `http://host.docker.internal:11434/v1`
(`.devcontainer/README.md`). An API key, if the server needs one, is read from
`ZETTEL_SCAN_LLM_API_KEY`.

- **`--llm-reasoning none`** turns off the thinking of models that think before answering (Qwen
  3.x): on a CPU, thinking takes minutes and thousands of tokens per receipt.
- **Ollama's context length:** Ollama gives a model only 4096 tokens (prompt and reply) unless
  told otherwise, on machines without much GPU memory. A receipt takes 700–1800 tokens and an
  answer without thinking ~150, but thinking takes thousands: the reply is cut off before the
  answer (`the server stopped the reply at its token limit`). For thinking, start Ollama with
  `OLLAMA_CONTEXT_LENGTH=16384` (the OpenAI-compatible API cannot set it per request).
- **Streaming:** every request asks for a streamed reply, so that the connection carries data
  while a model thinks (proxies cut off a silent one); on a terminal the CLI shows the tokens of
  thinking and of the answer so far. `--llm-timeout` (default 600 s) is how long it waits for
  the reply to start, and then for each piece of it.
- **`--llm-country`**: which country hints the model gets: `config` (default: the configured
  locale packs'), `none`, `ask` (the model names the country first, in the same conversation)
  or `ask-separately`; measured without effect (`docs/decisions.md`), so `none` is the plan.
- **`--llm-output`**: `json-schema` (default: the server constrains the answer to the schema),
  `json-object` (to JSON only) or `prompt` (no constraint; the JSON is taken from the reply).
  The schema is in the prompt in every mode.

## In the configuration

```toml
locale_packs = ["at", "de"]

[llm]
base_url = "http://localhost:11434/v1"
model = "qwen3.5:4b"
output = "json_schema"        # or "json_object", "prompt"
reasoning_effort = "none"
temperature = 0.0
# max_input_chars = 4000      # for models with a small context
# prompt = "..."              # replaces the built-in instruction
# items = true                # the items instead of a summary (slow)
```

The command line's `--llm-*` options override these.

## What the model is asked

The receipt's rows as text, an instruction (`DEFAULT_PROMPT` in `zettel_scan_core::llm`), the
countries, currencies and date formats of the configured locale packs, and the JSON schema of the
answer: merchant, VAT id, date, time, total, amount handed over, change, currency, payment method,
the card's last four digits, a summary of what was bought in a few words, and a category.
`--llm-items` (`items = true`) asks for the items instead: the answer gets several times longer,
which on a CPU costs minutes per receipt. The model copies values as printed; code
checks them (`PLAN.md` Phase 6b), e.g. derives the total from the amount handed over less the
change where the total row is unreadable.
