# Vision

We are building a hyper-modern and aggressively experimental MUD client. We do
NOT intend to pursue feature parity with the legacy MUD experience. Instead, we
are pushing the boundaries of what a text-based gaming experience can be.

Our ultimate goal is to explore how modern AI and ML techniques can enhance the
MUD experience.

# Philosophy

Our coding philosophy:

- Be simple, idiomatic, robust, and flexible in all things.
- Favor velocity over perfection, and iteration over planning.
- Do NOT over-engineer or overly-speculate design. We will evolve our
  architecture as we learn more about the problem space.
- Experiment aggressively with new ideas and technologies.

Additionally, this project will be an experiment in vibe coding and leveraging
new "software factory" paradigms. We should architect for testability and
modularity.

# Architecture

Our system should be composed of independent, loosely coupled components with
simple interfaces. Any particular "instance" or deployment of our system should
be a simple, intuitive composition of these components. A human should be able
to read through the components and their interfaces, and derive a useful mental
model of our architecture as a whole.

# Conventions

- **Fail fast and inform:** do not silently swallow errors, or attempt to
  recover or repair automatically. Fail eagerly and informatively. Do not
  convolute the code with elaborate, compensatory error handling and recovery logic.$$
- **Errors:** workspace crates return `Box<dyn Error + Send + Sync>` at their
  boundaries; the binary CLI (`main.rs`) uses qualified `anyhow::Result`
  throughout.
- **No sibling crate re-exports:** do not re-export another workspace crate or
  its public items through a crate's API (no `pub use halbarad_x as ...` or
  `pub use halbarad_x::Type`). Consumers depend on the owning crate directly;
  re-export only modules/items owned by the current crate.
- **Diff summaries include LOC split by impl +/- and test +/-:** When I ask you
  to summarize a diff, include the lines of code (LOC) split by implementation
  changes (+/-) and test changes (+/-).

# Hard technology dependencies

- Rust
- Tokio
- SeaORM

