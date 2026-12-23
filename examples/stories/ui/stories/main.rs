//! Every component of the design system. `whit stories` runs this.
mod badge;
mod notice;
mod rating;

fn main() {
    whit_story::export([rating::stories(), badge::stories(), notice::stories()]);
}
