# Static cuts and layouts

A schedule is a choice of how to evaluate a function. The client must
establish the dependency law that licenses each candidate. Here the
compiler evaluates ordinary Fe functions on small integer descriptions.
The library never infers independence of an arbitrary effectful map.

## Independent rows of chains

A labelled chain satisfies C(a,c) = C(b,c) ∘ C(a,b) for a ≤ b ≤ c and
C(a,a) is the identity. Pointwise mapping preserves this composition.
For a tile of r rows and c independent chains per row, at most
floor(work / (rc)) consecutive steps fit. Taking the largest legal group
minimizes the number of passes for that tile. Enumerate every complete
binary subtree that fits one frame. Minimize dispatch count, breaking
ties by the number of full passes over the input. The model assumes
equal cost per step, not a device latency prediction.

Zero is the no-plan result. For each admitted width, the frame capacity
check precedes multiplication of rows by columns. The objective uses
64-bit arithmetic at compile time only. The shader receives constants.

Word packing uses byte offsets. A byte at b starts at bit 8(b mod 4)
of its little-endian word, and belongs to lane floor(b/8). The mask
for the bytes preceding it within that word is 2^bit − 1. Clients
choose the encoding of each field. See demos/sphincs/fe/chains.

## Local transforms

An ordered tree with d binary layers has 2^d inputs. Uniform fusion of
g consecutive layers requires a local transform of size R = 2^g and g
must divide d. Search these legal cuts by successively halving the local
capacity. Selecting the largest feasible g minimizes d/g dispatches. The
capacity counts field elements, not registers or driver allocations.
Mixed-radix tails and empirical device selection remain outside this model.

For the 16-point Stockham client in demos/shapes/gpu-matrix let h be the
product of earlier radices, stride = 16/R, and lane = k h + j. Each lane
gathers x[lane + t stride] and multiplies by w^(j t stride/h). The local
shape transform with root w^stride contributes w^(v t stride). The total
exponent t (j + v h) stride/h is the phase of output digit j + v h.
Scatter to k R h + v h + j. Quotient and remainder recover k, v and j,
so no two invocations write the same value. At h = 1 the input factor
is one. At h R = 16 the outputs are in natural order.

The test compares each cut with an independent direct transform over
F17. Source and destination buffers are distinct. Output words 16 and
17 report the next h and the chosen radix. Word 18 is a guard.

The optional profiled_depth function uses a measured total device time
for each complete candidate. Add the assumed host overhead per pass and
choose the least total, preferring the smaller kernel at a tie. Measurements
are external inputs. The sample profile is a regression fixture only and
does not choose a production default. In the sample, two passes beat one
on device time alone. One wins above 34,745 ns extra per pass.
