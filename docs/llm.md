# Reading receipts with an LLM

A model reads the receipt's OCR text and answers in JSON; see `PLAN.md` §4.5 and Phase 6. Any
server speaking the OpenAI chat completions API works: llama.cpp's server, Ollama, vLLM, LM
Studio, LocalAI, or a hosted API (see *Hosted endpoints* below).

## Trying it with the CLI

```sh
# a photo: OCR, QR codes, the LLM's answer and the receipt extracted from it, each with its time
zettel-scan-cli scan photo.jpg --llm-model qwen3.5:9b

# a saved OCR result (zettel-scan-cli ocr photo.jpg > receipt.json): no OCR, quicker to iterate
zettel-scan-cli llm receipt.json --llm-model qwen3.5:9b

# the answer recorded for `eval` (fixtures/README.md)
zettel-scan-cli llm receipt.json --llm-model qwen3.5:9b \
  --llm-record fixtures/private/llm/receipt.qwen3.5-9b.json

# which output modes the endpoint supports
zettel-scan-cli llm-check --llm-model qwen3.5:9b
```

The endpoint defaults to Ollama on `http://localhost:11434/v1`; `--llm-url` names another. In the
dev container, Ollama on the host is `http://host.docker.internal:11434/v1`
(`.devcontainer/README.md`). An API key, if the server needs one, is read from
`ZETTEL_SCAN_LLM_API_KEY`.

- **`--llm-reasoning none`** (the default, also of `reasoning_effort` in the configuration) turns
  off the thinking of models that think before answering, such as Qwen 3.x: on a CPU, thinking
  takes minutes and thousands of tokens per receipt. `--llm-reasoning medium` turns it on; an
  empty value sends none, leaving the server's default.
- **`--llm-temperature`**: default the model's. At 0, qwen3.5:9b answered one receipt the same
  way twice, but repeated itself on another until the token limit (as Qwen's model card warns);
  at its default it read a Debit Mastercard once as debit, once as credit card. The user's card
  (`card_last4_map`) decides the payment anyway.
- **Ollama's context length:** Ollama gives a model only 4096 tokens (prompt and reply) unless
  told otherwise, on machines without much GPU memory. A receipt takes 700–1800 tokens and an
  answer without thinking ~150, but thinking takes thousands: the reply is cut off before the
  answer (`the server stopped the reply at its token limit`). For thinking, start Ollama with
  `OLLAMA_CONTEXT_LENGTH=16384` (the OpenAI-compatible API cannot set it per request).
- **Streaming:** every request asks for a streamed reply, so that the connection carries data
  while a model thinks (proxies cut off a silent one); on a terminal the CLI shows the tokens of
  thinking and of the answer so far. `--llm-timeout` (default 600 s) is how long it waits for
  the reply to start, and then for each piece of it.
- **The photo:** `scan` sends the receipt's photo with its text, cut to the paper, upright and
  scaled down to at most 1 megapixel, as a JPEG: with it, qwen3.5:9b read every merchant, date,
  time and total of the private receipts right (`docs/decisions.md`), at about a minute more per
  receipt on a CPU. `--llm-image <megapixels>` scales it otherwise, `--llm-image 0` sends none.
  The model must read images (Ollama: `vision` in `ollama show`). `llm` (an OCR result, no
  photo) and `llm-check` send text only. The checks always compare with the OCR text.
- **`--llm-output`**: `json-schema` (default: the server constrains the answer to the schema),
  `json-object` (to JSON only) or `prompt` (no constraint; the JSON is taken from the reply).
  The schema is in the prompt in every mode.

## In the configuration

```toml
currency = "EUR"              # of receipts that name none (the default)

[llm]
base_url = "http://localhost:11434/v1"
model = "qwen3.5:9b"
output = "json_schema"        # or "json_object", "prompt"
# reasoning_effort = "medium" # thinking on (default "none"; "": the server's default)
# max_input_chars = 4000      # for models with a small context
# prompt = "..."              # replaces the built-in instruction
# items = true                # the items instead of a summary (slow)
# image_megapixels = 0        # no photo (default 1)
# hosted = true               # accept sending receipt text to a server not on a private network
# hosted_photo = true         # .. and the photo
```

The command line's `--llm-*` options override these.

## Hosted endpoints

Receipt text tells where the user shops, what they buy and their card's last digits, so it
stays on a private network unless the user accepts otherwise. An endpoint whose host is not on
one is refused (by the CLI and the server alike) unless `hosted = true` (`--llm-hosted`), and
gets the receipt's photo only with `hosted_photo = true` too (`--llm-hosted-photo`): a photo can
show more than the receipt.

Private are loopback, RFC 1918, IPv6 unique local and link-local addresses, Tailscale's
(100.64.0.0/10), `localhost`, names without a dot (e.g. a container's), and names under
`.local`, `.localhost`, `.internal`, `.lan`, `.home.arpa` and `.ts.net`. Another name is
resolved: private if all its addresses are; one that does not resolve is refused unless
`hosted = true`.

## What the model is asked

The receipt's rows as text, an instruction (`DEFAULT_PROMPT` in `zettel_scan_core::llm`, in
English without words of any receipt's language), the user's categories if any, and the JSON
schema of the answer: merchant, VAT id, date, time, total, amount handed over, change, currency, payment method,
the card's last four digits, a summary of what was bought in a few words, and a category.
`--llm-items` (`items = true`) asks for the items instead: the answer gets several times longer,
which on a CPU costs minutes per receipt. The model copies values as printed; code
checks them (`PLAN.md` Phase 6b), e.g. derives the total from the amount handed over less the
change where the total row is unreadable.

With a ledger to book to (`scan --book`), a **second request** may follow (`CHOICE_PROMPT`,
`choice_request`; `PLAN.md` Phase 8): text only and short (on a laptop CPU with qwen3.5:9b about
17 s against the first's 2.5 minutes). It shows what the receipt says (the merchant read, its
top rows, the description, the total), the ledger's merchants it may be with how the user
categorized their bookings (`19 purchases: Groceries 84%, Household 10%, others 5%`), and the user's
categories; the answer is one of the merchants (or null) and a category. It is sent only if it
can change something: the merchant is not certain (no key or name found it), or the first
request's category is not the merchant's most common.
