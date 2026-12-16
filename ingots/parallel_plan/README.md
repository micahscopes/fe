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
equal cost per step.

Zero is the no-plan result. For each admitted width, the frame capacity
check precedes multiplication of rows by columns. The objective uses
64-bit arithmetic at compile time only. The shader receives constants.

Word packing uses byte offsets. A byte at b starts at bit 8(b mod 4)
of its little-endian word, and belongs to lane floor(b/8). The mask
for the bytes preceding it within that word is 2^bit − 1. Clients
choose the encoding of each field.

## Local transforms

An ordered tree with d binary layers has 2^d inputs. Uniform fusion of
g consecutive layers requires a local transform of size R = 2^g and g
must divide d. Search these legal cuts by successively halving the local
capacity. Selecting the largest feasible g minimizes d/g dispatches. The
capacity counts field elements.
Mixed-radix tails and empirical device selection remain outside this model.

Both objectives use one enumeration. A closed Fe trait provider supplies
the score at compile time. The profile supplies one measured total per
complete candidate in nanoseconds, indexed by depth minus one. Zero means
unmeasured. Add the requested boundary overhead per dispatch, or use zero
overhead for measurements that already include the host. Ties favor smaller
cuts. The profile never grants permission to exceed a resource limit.

The 16-point and 65,536-point examples are fixtures for the measured
device. In the larger example the best depth changes from two to four
when the objective includes a browser status read after each dispatch.

## One output with several readers

A producer may supply the same immutable intermediate at a pass boundary
or retain a copy until the region completes. Combine reader demands
before choosing a route. For two readers of the same value, encoding
and lifetime, the law for every route and budget is

    route.serves(combine(a,b), budget)
        == (route.serves(a,budget) && route.serves(b,budget))

Here both a and b request the value. An unused port belongs to the
private planner. A retained copy charges its payload once regardless
of reader count. An early reader requires the producer to stop before
the next step. Extra storage cannot satisfy that deadline.

Pass complete per-program prices and one Publication per row to
publication_choice. The returned index identifies the program with the
first lowest feasible price. N means no choice, including missing
prices. The caller must check each program's geometry, buffer lifetime
and representation independently. The payload budget excludes guards,
readback storage and ordinary result space. The host budgets those too.

In the compact transform, prefix_launch applies this rule to three
register decompositions and one explicit first-layer boundary. With
65,536 spare words the measured late reader selects two passes.
Removing one word or adding an early reader selects four. The
decomposition and price tables belong to this client. The publication
law is independent of the operation performed in a layer.
