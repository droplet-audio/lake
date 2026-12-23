# t5-quantized (vendored)

The quantized T5 model of [candle](https://github.com/huggingface/candle): one file,
`candle-transformers/src/models/quantized_t5.rs` of release 0.11.1, as `src/lib.rs`. Copyright the
candle authors, MIT OR Apache-2.0 (see the two licence files).

It is here because release 0.11.1 computes T5's relative position buckets wrongly in two places,
and a fine-tuned flan-t5 then writes different titles than it does in PyTorch (13 of 30 clips in
our check):

1. the decoder's self-attention used the two-directional formula of the encoder, which is wrong
   once a title is longer than 8 tokens;
2. distances further back than `relative_attention_max_distance` were not clamped to the last
   bucket, which is wrong once the input is longer than 128 tokens.

What differs from the original:

- the buckets come from the new `relative_position_bucket` function, which follows the Python
  reference (`T5Attention._relative_position_bucket`), and `T5Attention` remembers whether it
  belongs to the decoder (`bidirectional`);
- with `use_cache` on, the decoder's cross-attention computes the keys and values of the encoder's
  output once and keeps them until `clear_kv_cache` (the original computes them at every step).
  Call `clear_kv_cache` before decoding for another input;
- the encoder's output may be one row for a whole batch of candidates: attention multiplies with
  `broadcast_matmul`;
- the new `T5ForConditionalGeneration::reorder_kv_cache(rows)` makes row `i` of the decoder's
  self-attention cache what row `rows[i]` held, so that in a beam search each candidate goes on
  from the one it grew out of;
- the `use` lines name the crates (`candle_core`, `candle_transformers`) instead of `crate`,
  and the file went through `cargo fmt`, which Lake's check runs over it.

With both corrections the log-probabilities of a fine-tuned flan-t5-base match PyTorch to four
decimals. Lake's tests are in `crates/lake-ml/src/title_t5.rs`: the function against values of
the reference, and a tiny model that must write what PyTorch writes.

Not corrected here: a T5 with tied output weights has its output multiplied by the square root
of the model's width where the reference divides by it. flan-t5 does not take that path, and
Lake refuses a model that would.

To drop this copy: once a candle release computes the same buckets (`writes_what_pytorch_writes`
passes with `candle_transformers::models::quantized_t5`), depend on it instead.
