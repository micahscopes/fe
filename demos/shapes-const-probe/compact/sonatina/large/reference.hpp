// Independent radix-two decimation in time, using canonical multiplication.
// Linearity keeps Montgomery-scaled samples in that representation.
inline uint32_t power(uint64_t x, unsigned e) {
  uint64_t result = 1;
  for (; e; e >>= 1, x = x * x % P)
    if (e & 1)
      result = result * x % P;
  return result;
}
inline Words reference(Words a) {
  for (unsigned i = 1, j = 0; i < N; ++i) {
    unsigned bit = N >> 1;
    while (j & bit) {
      j ^= bit;
      bit >>= 1;
    }
    j ^= bit;
    if (i < j)
      std::swap(a[i], a[j]);
  }
  for (unsigned len = 2; len <= N; len *= 2) {
    auto root = power(31, (P - 1) / len);
    Words twiddle(len / 2, 1);
    for (unsigned j = 1; j < len / 2; ++j)
      twiddle[j] = uint64_t(twiddle[j - 1]) * root % P;
    for (unsigned i = 0; i < N; i += len)
      for (unsigned j = 0; j < len / 2; ++j) {
        uint32_t x = a[i + j],
                 y = uint64_t(a[i + j + len / 2]) * twiddle[j] % P;
        a[i + j] = x + y >= P ? x + y - P : x + y;
        a[i + j + len / 2] = x >= y ? x - y : x + P - y;
      }
  }
  return a;
}
inline void fixtures(Words (&inputs)[3], Words (&expected)[3]) {
  for (auto &row : inputs)
    row.resize(N);
  inputs[0][1] = (uint64_t{1} << 32) % P;
  uint32_t x = 17;
  for (unsigned i = 0; i < N; i++) {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    inputs[1][i] = x % P;
    inputs[2][i] = i % 3 == 0 ? 0 : i % 3 == 1 ? 1 : P - 1;
  }
  for (unsigned i = 0; i < 3; ++i)
    expected[i] = reference(inputs[i]);
}
