package levels

type Slots uint16

const (
	Idle Slots = 0
	Half Slots = 35
	Full Slots = 70
)

// Repeated increments model a right-associated sum from a code generator.
const Measured = Slots(0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5 + (0.5))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))
const Restored Slots = ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^Full

// Each batch has 70,000 bytes, even though the literals are short.
const (
	record   = "1234567"
	row      = record + record + record + record + record + record + record + record + record + record
	page     = row + row + row + row + row + row + row + row + row + row
	stack    = page + page + page + page + page + page + page + page + page + page
	batch    = stack + stack + stack + stack + stack + stack + stack + stack + stack + stack
	Archived = Slots(len(batch) / 1000)
)

func Complete(s Slots) {
	switch s {
	case Idle, Measured, Restored:
	}
}

func Partial(s Slots) {
	switch s {
	case Idle, Half:
	}
}

var Limits = map[Slots]int{Idle: 1}
