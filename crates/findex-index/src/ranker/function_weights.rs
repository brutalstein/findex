// Written by validation/harness/fit_functions.py; do not edit by hand.
#![allow(clippy::excessive_precision, clippy::approx_constant)]
#![cfg_attr(rustfmt, rustfmt_skip)]

use super::functions::FunctionSignals;
use super::links::LinkSignals;

// ALONE
pub(super) const ALONE: FunctionSignals = [
    0.04064004, // file_score
    -0.19824873, // file_place
    0.6061302, // file_share
    0.18205103, // file_pointed
    0.21295387, // auxiliary
    -0.18745558, // file_functions
    0.10554265, // text
    -0.022618048, // own_text
    -0.59077704, // coverage
    0.98677367, // title_text
    0.9509798, // window
    -0.29746306, // share_in_file
    0.39227343, // place_in_file
    0.95620537, // rarest
    0.4298391, // name_weight
    0.2868317, // name_precision
    0.3148845, // name_title
    0.0049612033, // name_written
    0.40164262, // name_code
    0.2704897, // qualified
    -0.15056133, // class_written
    0.4499726, // class_weight
    0.026595788, // namesakes
    0.05931789, // in_frame
    1.3963549, // named_line
    0.39322096, // phrase
    0.12899573, // uses_names
    0.3640979, // uses_code
    0.37298805, // lines
    -0.18441507, // method
    0.3143106, // private
    0.8357041, // unmatched
    -0.2729141, // class_text
    0.32228255, // neighbour_text
    0.41559792, // prose_text
    0.9321365, // pairs
    0.1880932, // name_in_title
    0.6578596, // class_in_title
    0.32616872, // stem_weight
    0.13150808, // stem_precision
    0.12969962, // folder_weight
    -1.8052313, // role_sample
    -1.3663212, // role_built
    -0.61935985, // role_tooling
    -3.4366016, // role_declared
    0.7176167, // own_share
    -0.30914846, // best_of_file
    -0.49896806, // wide_window
];
// end

// TOGETHER
pub(super) const TOGETHER: (FunctionSignals, LinkSignals) = (
[
    0.0, // file_score
    0.0, // file_place
    0.0, // file_share
    0.0, // file_pointed
    0.0, // auxiliary
    0.0, // file_functions
    0.0, // text
    0.0, // own_text
    0.0, // coverage
    0.0, // title_text
    0.0, // window
    0.0, // share_in_file
    0.0, // place_in_file
    0.0, // rarest
    0.0, // name_weight
    0.0, // name_precision
    0.0, // name_title
    0.0, // name_written
    0.0, // name_code
    0.0, // qualified
    0.0, // class_written
    0.0, // class_weight
    0.0, // namesakes
    0.0, // in_frame
    0.0, // named_line
    0.0, // phrase
    0.0, // uses_names
    0.0, // uses_code
    0.0, // lines
    0.0, // method
    0.0, // private
    0.0, // unmatched
    0.0, // class_text
    0.0, // neighbour_text
    0.0, // prose_text
    0.0, // pairs
    0.0, // name_in_title
    0.0, // class_in_title
    0.0, // stem_weight
    0.0, // stem_precision
    0.0, // folder_weight
    0.0, // role_sample
    0.0, // role_built
    0.0, // role_tooling
    0.0, // role_declared
    0.0, // own_share
    0.0, // best_of_file
    0.0, // wide_window
],
[
    0.0, // callee_of_best
    0.0, // caller_of_best
    0.0, // callee_sum
    0.0, // caller_sum
    0.0, // override
    0.0, // named_by_best
    0.0, // names_best
    0.0, // walk
    0.0, // used_by
    0.0, // uses
    0.0, // type_of
    0.0, // callee_of_named
    0.0, // callee_of_short
    0.0, // callee_twice_removed
    0.0, // only_callee
    0.0, // caller_of_named
    0.0, // callee_of_first
    0.0, // file_best
    0.0, // file_mass
    0.0, // place_in_file
    0.0, // ahead_in_file
    0.0, // file_second
    0.0, // beside
],
);
// end

// TREES
pub(super) const ROOTS: &[u16] = &[];
pub(super) const NODES: &[(u8, f32, i16, i16)] = &[];
pub(super) const LEAVES: &[f32] = &[];
// end
