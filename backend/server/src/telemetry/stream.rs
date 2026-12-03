//! Spans for streams.
//!
//! `tracing::Instrument` covers futures only. A stream that is polled after
//! the function that built it returns (an SSE body, for example) loses its
//! span unless it is wrapped with [`InstrumentStream::instrument_stream`].

use std::{
    pin::Pin,
    task::{Context, Poll},
};

use futures_util::Stream;
use tracing::Span;

/// A stream that enters `span` each time it is polled.
pub struct InstrumentedStream<S> {
    inner: Pin<Box<S>>,
    span: Span,
}

impl<S: Stream> Stream for InstrumentedStream<S> {
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = &mut *self;
        let _entered = this.span.enter();
        this.inner.as_mut().poll_next(cx)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

pub trait InstrumentStream: Stream + Sized {
    /// Polls this stream inside `span`. The span stays open until the stream
    /// is dropped.
    fn instrument_stream(self, span: Span) -> InstrumentedStream<Self> {
        InstrumentedStream {
            inner: Box::pin(self),
            span,
        }
    }

    /// Polls this stream inside the span that is current now.
    fn in_current_span_stream(self) -> InstrumentedStream<Self> {
        self.instrument_stream(Span::current())
    }
}

impl<S: Stream> InstrumentStream for S {}
