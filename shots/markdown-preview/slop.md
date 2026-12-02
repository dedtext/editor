# Refactoring Plan: Unifying the Counting Pipeline

## Overview

This document outlines a comprehensive plan for refactoring the counting pipeline in order to improve maintainability, performance, and extensibility across the codebase, while ensuring that existing behavior is preserved and that the migration path remains as smooth as possible for downstream consumers who may depend on the current interfaces. The current implementation has grown organically over time, and as a result there are now several overlapping abstractions — notably `Counter`, `LineCounter`, and `StreamCounter` — that each handle slightly different subsets of the same underlying responsibility, which leads to duplicated logic, inconsistent error handling, and a general increase in the cognitive load required to understand how a single file flows from being opened to being reported.

It is important to note that this refactor is not intended to change any user-facing behavior. Instead, the primary goal is to consolidate the existing abstractions into a single, well-defined pipeline with clearly separated stages, so that future features such as Unicode-aware word segmentation, parallel directory traversal, and pluggable output formats can be implemented without requiring invasive changes to multiple modules at once. By establishing a clean foundation now, we can significantly reduce the risk associated with these upcoming changes and make it easier for new contributors to get up to speed.

## Current State Analysis

After a thorough review of the existing code, several key issues have been identified that contribute to the current complexity. First, the `Counter` trait is implemented in three different places, each with its own buffering strategy, which means that a bug fixed in one implementation is frequently not fixed in the others; this has already happened at least twice in the past quarter, as documented in the issue tracker. Second, error handling is inconsistent: some paths return `io::Error` directly, others wrap the error in a custom `CountError`, and a few simply log the error and continue, which makes it difficult to reason about what will happen when, for example, a file is deleted between being listed and being opened.

Additionally, the reporting layer is tightly coupled to the counting layer, since `StreamCounter` writes its results directly to standard output rather than returning a structured value. This coupling makes it effectively impossible to test the counting logic in isolation without capturing stdout, and the coupling also prevents us from supporting alternative output formats such as JSON without duplicating the counting code. Furthermore, the current design does not lend itself well to parallelism, because shared mutable state is threaded through several layers in a way that would require significant locking to make safe.

## Proposed Approach

The proposed approach consists of three phases, each of which can be landed independently and verified against the existing test suite before moving on to the next:

- **Phase 1: Introduce a unified `Pipeline` type.** This type will own the stages of reading, segmenting, and tallying, and will expose a single entry point that returns a structured `Report` value rather than writing output directly, which will immediately make the core logic testable in isolation.
- **Phase 2: Migrate existing callers.** Each of the three current counters will be reimplemented as a thin wrapper around `Pipeline`, preserving their public signatures so that downstream code continues to compile, while their internal duplicated logic is removed.
- **Phase 3: Remove the legacy abstractions.** Once all callers have been migrated and a full release cycle has passed without regressions, the wrappers will be deprecated and eventually removed, completing the consolidation.

## Risks and Mitigations

As with any significant refactor, there are a number of risks that should be carefully considered. The most notable risk is that subtle differences in buffering behavior between the existing implementations could result in slightly different counts for edge cases such as files without a trailing newline, files containing invalid UTF-8, or extremely large files that exceed the default buffer size; to mitigate this, we will add a comprehensive set of golden tests that capture the current output for a wide variety of inputs before any code is changed, and we will run these tests in CI throughout the migration.

Another potential risk is performance regression, since introducing an additional layer of abstraction could in theory add overhead to the hot path. However, preliminary benchmarking suggests that the overhead is negligible — well under one percent on the existing benchmark suite — and the consolidation may in fact improve performance by allowing us to apply a single, well-tuned buffering strategy everywhere rather than three separately tuned ones.

## Conclusion

In summary, this refactor represents a meaningful investment in the long-term health of the codebase. By consolidating overlapping abstractions, standardizing error handling, and decoupling counting from reporting, we will be well-positioned to deliver the next generation of features while reducing maintenance burden and improving the experience for both users and contributors.
