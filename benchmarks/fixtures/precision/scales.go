package scales

type Gauge int

const (
	huge    = 0x1p12000
	far     = 1e1000000
	biggest = 0x1p2147483646

	None   = Gauge(0)
	Lost   = Gauge(huge + 1 - huge)
	One    = Gauge(1)
	Unit   = Gauge(huge * 0x1p-12000)
	Single = Gauge(far / far)
	Limit  = Gauge(biggest / biggest)
	Two    = Gauge(2)
	Double = Gauge((far + far) / far)
)

var labels = map[Gauge]string{Single: "one"}

func Complete(g Gauge) {
	switch g {
	case None, One, Two:
	}
}

type Mark float64

const (
	Half  Mark = .5
	Ratio Mark = 0x1p9000 / 0x1p9001
	Zero  Mark = 1e-2000000
	Empty Mark = 0
	Full  Mark = 1e6000 / 1e6000
)

func Label(m Mark) {
	switch m {
	case Full:
	}
}
