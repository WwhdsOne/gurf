package access

type Permission uint64
type Feature uint64

const (
	Read Permission = 1 << ((iota + 1) * 2)
	Write
	Share
)

const (
	base       = 1 << 2
	Edit       = Write | Read
	Audit      = Permission(1) << (32 + 31)
	High       = Permission(0x8000_0000_0000_0000)
	Everything = Permission((1 << 64) - 1)
)

const (
	View    Feature = 4
	Change  Feature = 0b1_0000
	Publish Feature = (1 << 7) / 2
	Both    Feature = (View | Change | Publish) &^ Publish
	Sign    Feature = 1 << 63
	All     Feature = 0xffff_ffff_ffff_ffff
)

type Label string

const (
	Public Label = "public"
	Hidden Label = "priv" + "ate"
	Secret Label = "pr\x69vate"
)

type Code uint8

const (
	Active Code = 'A'
	Paused Code = 'A' + 1
	Held        = Code(66)
	Closed      = ^Code(0)
	End    Code = 255
)
