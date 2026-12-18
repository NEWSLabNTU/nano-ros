// Copyright 2008, Willow Garage, Inc. All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
//    * Redistributions of source code must retain the above copyright
//      notice, this list of conditions and the following disclaimer.
//
//    * Redistributions in binary form must reproduce the above copyright
//      notice, this list of conditions and the following disclaimer in the
//      documentation and/or other materials provided with the distribution.
//
//    * Neither the name of the Willow Garage nor the names of its
//      contributors may be used to endorse or promote products derived from
//      this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
// ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
// LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
// CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
// SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
// INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
// CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
// ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
// POSSIBILITY OF SUCH DAMAGE.

// nano-ros: AUTHORED, standing for upstream's `tf2/convert.hpp` (geometry2
// 0.25.24, see UPSTREAM.toml). It keeps the conversion
// entry points every `tf2_*` conversion header implements: the generic
// `toMsg` / `fromMsg` declarations and both `convert` overloads, which
// dispatch exactly as upstream's do.
//
// Left out, because each reaches what nano-ros does not carry: `doTransform`,
// `getTimestamp` and `getFrameId` (`tf2::Stamped`, `std::string`,
// `std::chrono`), and the covariance helpers (`std::array`). Upstream asks
// `rosidl_generator_traits::is_message` whether a type is a message; a
// nano-ros message is a generated struct with a static `TYPE_NAME`, so that is
// the question asked here, with no standard header, so this parses on every
// target.

#ifndef TF2__CONVERT_HPP_
#define TF2__CONVERT_HPP_

#include "tf2/impl/convert.hpp"
#include "tf2/visibility_control.h"

namespace tf2
{
namespace nros_detail
{
/// Is `T` a generated nano-ros message? Every one carries `TYPE_NAME`.
template<class T>
struct is_message
{
private:
  template<class U>
  static char test(decltype(&U::TYPE_NAME));
  template<class U>
  static long test(...);

public:
  static constexpr bool value = sizeof(test<T>(nullptr)) == sizeof(char);
};
}  // namespace nros_detail

/**\brief Function that converts from one type to a ROS message type. It has to be
 * implemented by each data type in tf2_* (except ROS messages) as it is
 * used in the "convert" function.
 * \param a an object of whatever type
 * \return the conversion as a ROS message
 */
template<typename A, typename B>
B toMsg(const A & a);

/**\brief Function that converts from a ROS message type to another type. It has to be
 * implemented by each data type in tf2_* (except ROS messages) as it is used
 * in the "convert" function.
 * \param a a ROS message to convert from
 * \param b the object to convert to
 */
template<typename A, typename B>
void fromMsg(const A &, B & b);

/**\brief Function that converts any type to any type (messages or not).
 * Matching toMsg and from Msg conversion functions need to exist.
 * If they don't exist or do not apply (for example, if your two
 * classes are ROS messages), just write a specialization of the function.
 * \param a an object to convert from
 * \param b the object to convert to
 */
template<class A, class B>
void convert(const A & a, B & b)
{
  impl::Converter<nros_detail::is_message<A>::value,
    nros_detail::is_message<B>::value>::convert(a, b);
}

template<class A>
void convert(const A & a1, A & a2)
{
  if (&a1 != &a2) {
    a2 = a1;
  }
}
}  // namespace tf2

#endif  // TF2__CONVERT_HPP_
