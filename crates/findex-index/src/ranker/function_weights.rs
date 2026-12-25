//! Fitted by `validation/harness/fit_functions.py`. Do not edit by hand.

use super::functions::FunctionSignals;

pub(super) const WEIGHTS: FunctionSignals = [
    0.0849,  // file_score
    -0.1991, // file_place
    0.4418,  // file_share
    0.0705,  // file_pointed
    0.3521,  // auxiliary
    -0.1636, // file_functions
    0.2619,  // text
    -0.2591, // own_text
    -0.3794, // coverage
    0.9100,  // title_text
    0.7068,  // window
    -0.2191, // share_in_file
    0.4370,  // place_in_file
    0.9486,  // rarest
    0.3377,  // name_weight
    0.1697,  // name_precision
    0.2612,  // name_title
    0.1023,  // name_written
    -0.0962, // name_called
    0.4481,  // name_code
    0.1381,  // qualified
    -0.0969, // class_written
    0.5264,  // class_weight
    0.0226,  // namesakes
    0.2012,  // in_frame
    1.4104,  // named_line
    0.3495,  // phrase
    0.0311,  // phrases
    -0.0500, // uses_names
    0.4267,  // uses_code
    0.3746,  // lines
    -0.2840, // method
    -0.0265, // constructor
    0.3556,  // private
    0.1160,  // nested
    0.0000,  // similar
    0.0000,  // similar_name
    -0.2037, // class_text
    0.1589,  // neighbour_text
    -0.1131, // snippet_text
    0.2005,  // prose_text
    0.9587,  // pairs
    0.1097,  // lead
    0.4556,  // name_early
    -0.2491, // name_in_title
    0.5295,  // class_in_title
    0.2415,  // stem_weight
    0.1580,  // stem_precision
    0.0853,  // folder_weight
    -1.6644, // role_sample
    -3.2894, // role_built
    -0.4604, // role_tooling
    -0.7356, // role_migration
    -3.8563, // role_declared
    0.8038,  // own_share
    -0.4432, // best_of_file
    0.1386,  // name_all
    -0.1970, // wide_window
];
