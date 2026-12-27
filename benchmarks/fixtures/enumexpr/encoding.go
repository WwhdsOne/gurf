package access

type Marker string

const (
	Raw      Marker = "\xff"
	Octal    Marker = "\377"
	Encoded  Marker = "\xc3" + "\xbf"
	Unicode  Marker = "ÿ"
	FromRune        = Marker('\xff')
)

type Size int

const (
	OneByte  = Size(len("\xff"))
	TwoBytes = Size(len("ÿ"))
)

func OnlyRaw(m Marker) {
	switch m {
	case Raw:
	}
}
func OnlyShort(s Size) {
	switch s {
	case OneByte:
	}
}
