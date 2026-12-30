//! The one interface between search and a language model.
//!
//! A *state* is a prefix of text. States form a tree, so candidates that share a beginning share
//! the work done for it. To support a new model or language, implement [`LanguageModel`].

/// Model-specific prefix handle valid during a search.
pub type State = u32;
/// Model-specific vocabulary index.
pub type Token = u32;

/// Batched prefix scoring interface used by the decoder.
pub trait LanguageModel: Send {
    /// A read-only feature vector for local dictation feedback. It must not
    /// invalidate any typing states or advance the prefix search.
    fn features(&self, _before: &str) -> Option<crate::context::Features> {
        None
    }

    /// Read evidence from a prefix already evaluated by the speech search.
    /// Missing or evicted states fall back to lexical features.
    fn prefix_features(&self, before: &str, _state: Option<State>) -> Option<crate::context::Features> {
        self.features(before)
    }

    /// Evaluate a short prefix once on an explicit edit, outside the typing search.
    fn correction_features(&mut self, before: &str) -> Option<crate::context::Features> {
        self.features(before)
    }

    /// The token for one piece of text (for a character model, one character).
    fn token(&self, piece: &str) -> Option<Token>;

    /// Splits text into tokens. Text the model does not know becomes `None`.
    fn tokenize(&self, text: &str, out: &mut Vec<Option<Token>>) {
        let mut buffer = [0u8; 4];
        out.extend(text.chars().map(|c| self.token(c.encode_utf8(&mut buffer))));
    }

    /// Number of vocabulary items used for the uniform probability baseline.
    fn vocab_size(&self) -> usize;

    /// The number of states a single search may add after [`begin`](Self::begin).
    fn search_capacity(&self) -> usize;

    /// Try to extend the current search without losing any states. Returns
    /// the total budget after the request. A new search starts with the
    /// ordinary [`search_capacity`](Self::search_capacity) again.
    fn extend_search(&mut self) -> usize {
        self.search_capacity()
    }

    /// Whether the same token paths will have exactly the same scores as in
    /// the previous search. Adaptive models can leave reuse disabled.
    fn can_reuse_scores(&self, _context: &str) -> bool {
        false
    }

    /// Starts a search after `context` and returns its state. Work from the previous search is
    /// reused when the context still matches and `reserve` more states fit.
    fn begin(&mut self, context: &str, reserve: usize) -> State;

    /// Adds one token after `state`, or returns the existing state for it. Cheap: the model runs
    /// in [`evaluate`](Self::evaluate). `None` stands for text the model does not know.
    fn append(&mut self, state: State, token: Option<Token>) -> State;

    /// Runs the model once for all states added since the last call.
    fn evaluate(&mut self);

    /// Natural-log probabilities of `tokens` following an evaluated `state`.
    fn log_probs(&mut self, state: State, tokens: &[Token], out: &mut Vec<f32>);

    /// Forgets all text, for example after a password field.
    fn clear(&mut self);
}
