# tiny-t5

A T5 of two layers (16 dimensions, 60 words it knows) with random weights, for the test
`writes_what_pytorch_writes` in `crates/lake-ml/src/title_t5.rs`. It titles nothing sensibly; it is
here so that Lake's flan-t5 engine can be held to PyTorch without a trained model or a transcript
in the repository.

- `model.gguf`: the weights as 32-bit floats, with an output layer of its own like flan-t5.
- `config.json`: as transformers 5 saves a flan-t5 (`tie_word_embeddings` true,
  `scale_decoder_outputs` false).
- `tokenizer.json`: one token a word, saved with a truncation of 32 tokens, which is what a
  fine-tune leaves in the file.
- `expected.json`: six passages of random words from the vocabulary (12 to 500 words) and the
  title PyTorch (transformers 5.27.1) writes for each with the engine's settings: the prefix,
  400 input tokens, 4 beams, 20 new tokens.

Made by `title-model/titler-finetune-v0/scripts/tiny_t5_fixture.py` in the `ml-training`
repository (seed 5). Random numbers and a word list of ours: no model, recording or text of anyone
else's is in it. Same licence as Lake.
