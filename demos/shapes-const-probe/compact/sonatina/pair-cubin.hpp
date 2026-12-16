#pragma once
#include <algorithm>
#include <cstdint>
#include <filesystem>
#include <string>
#include <vector>

// Recheck the actual table at pipeline creation. Only a matching local
// identity mask may select a specialized kernel. The generic file remains
// valid for every parameter buffer, including stale profile/table pairs.
inline std::string pair_cubin(const std::string &root, unsigned start,
                              unsigned width, unsigned publish,
                              const std::vector<uint32_t> &table) {
  constexpr unsigned half = 32768;
  constexpr uint32_t prime = 2013265921;
  constexpr uint32_t one = (uint64_t{1} << 32) % prime;
  auto base = root + "/cuda-" + std::to_string(start) + "-" +
              std::to_string(width) + "-" + std::to_string(publish);
  unsigned mask = 0;
  for (unsigned p = 0; p < 2 * width; ++p) {
    auto first = table.begin() + (2 * start + p) * half;
    if (std::all_of(first, first + half,
                    [](uint32_t word) { return word % prime == one; }))
      mask |= 1u << p;
  }
  auto path = base + "-u" + std::to_string(mask) + ".cubin";
  if (mask && std::filesystem::exists(path))
    return path;
  return base + ".cubin";
}
