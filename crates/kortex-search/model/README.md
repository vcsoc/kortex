# Embedded embedding model

`minilm-l6-v2.f16.safetensors`, `tokenizer.json` and `config.json` are
[sentence-transformers/all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2)
(revision `1110a243fdf4706b3f48f1d95db1a4f5529b4d41`), licensed **Apache-2.0** (see
`packaging/notices/all-MiniLM-L6-v2/`). Original authors: Nils Reimers, Iryna Gurevych and the
sentence-transformers project; base model `nreimers/MiniLM-L6-H384-uncased`.

The only change is `convert_f16.py`: 2-D float32 weights are stored as float16 (90 MB to 45 MB).
Biases and LayerNorm stay float32 and the runtime widens everything to float32, so results are
unchanged in practice (benchmark P@10 0.837 for both). The files are compiled into Kortex by
`src/bundled.rs`, which pins their BLAKE3 digests; `cargo test` fails if they ever differ.
