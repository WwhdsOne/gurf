package windows

type Bucket uint64

const (
	block = 1 << 400
	minor = 1.0 / 3

	First   = Bucket((block + 1) - block)
	Opening = Bucket(minor * 3)
	Second  = Bucket((block << 1) / block)
	Next    = Bucket((1 << 257) >> 256)
	Last    = Bucket(0x1.8p+2)
	Closing = Bucket((block + 6) & 0xff)
	High    = Bucket((block >> 337) | (block & 7))
	SignBit = Bucket(1 << 63)
)

var Names = map[Bucket]string{
	First:  "first",
	Second: "next",
}

func Remaining(b Bucket) {
	switch b {
	case Opening, SignBit:
	}
}

func Complete(b Bucket) {
	switch b {
	case First, Next, Last, High:
	}
}

type Ratio float64

const (
	Half    Ratio = 1.0 / 2
	Middle  Ratio = .125 + 0.375
	Small   Ratio = 0.1 + 0.2
	Low     Ratio = 3e-1
	Third   Ratio = minor
	Precise Ratio = 0x1.5555555555555p-2
)

func Read(r Ratio) {
	switch r {
	case Middle:
	}
}

type Tick float32

const (
	Base     Tick = 1 << 24
	Rounded  Tick = 16777217
	Later    Tick = 16777218
	JustOver Tick = 16777217.0000000000000001
)

var Counters = map[Tick]int{Later: 1}
