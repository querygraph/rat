// The same packing rule as words.pair, with the high word first.
// Change 32 to 31 and check the comparison again.
struct FK {
    static unsigned long long under(unsigned row, unsigned sub) {
        return (static_cast<unsigned long long>(row) << 32) | sub;
    }
};
