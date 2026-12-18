///
// nano-ros: AUTHORED. `<tl/expected.hpp>` is where libexpected-dev installs
// tl::expected, and some ported packages include it by that path. It is the
// same library, so this forwards to the one pinned copy,
// `<tl_expected/expected.hpp>` (tl_expected 1.3.2, see UPSTREAM.toml). That
// header prints a deprecation message pointing at THIS path; a port that
// already uses this path does not get it.
///

#ifndef NROS_TL_EXPECTED_FORWARD_HPP
#define NROS_TL_EXPECTED_FORWARD_HPP

#ifndef SILENCE_DEPRECATION_WARNINGS
#define SILENCE_DEPRECATION_WARNINGS
#define NROS_TL_EXPECTED_FORWARD_SILENCED_
#endif
#include <tl_expected/expected.hpp>
#ifdef NROS_TL_EXPECTED_FORWARD_SILENCED_
#undef SILENCE_DEPRECATION_WARNINGS
#undef NROS_TL_EXPECTED_FORWARD_SILENCED_
#endif

#endif // NROS_TL_EXPECTED_FORWARD_HPP
