package worker

import (
	"net/http"

	"example.org/genericfunc/checks"
	"example.org/genericfunc/flow"
)

func Process(id uint64, jobs checks.Queue, steps checks.Group, retry checks.Check) {
	flow.Apply(id, checks.Validate)
	flow.Apply(id, func(n uint64) error { return checks.Validate(n) })
	flow.Apply(id, checks.Size)
	if err := flow.Apply(id, checks.Validate); err != nil {
		return
	}
	validate := flow.Bind(id, checks.Validate)
	validate()
	check := flow.Freeze(id, checks.Validate)
	check()
	retry()
	jobs["batch"][0]()
	stage := flow.Head(steps, "batch")
	stage.Run(id)
	flow.Apply(id, stage.Run)
}

func Total(id uint64, cb func(uint64) uint, stages map[string][]flow.Stage[uint64, uint]) uint {
	size, _ := flow.Try(id, checks.Measure)
	a := uint(size)
	b := uint(flow.Apply(id, checks.Size))
	c := uint(flow.Apply(id, cb))
	d := uint(flow.Head(stages, "batch").Run(id))
	compute := flow.Bind(id, checks.Size)
	e := uint(compute())
	return a + b + c + d + e + uint(id)
}

func Healthy(id uint64) bool {
	response := flow.Apply(id, checks.Fetch)
	return response.StatusCode == http.StatusOK
}

func Closed(id uint64) int {
	response := flow.Apply(id, checks.Fetch)
	defer response.Body.Close()
	return response.StatusCode
}

func Forward(id uint64, err error, stage flow.Stage[uint64, error], table []func(uint64) bool) {
	pass := flow.Echo[error]
	pass(err)
	flow.Apply(err, flow.Echo[error])
	flow.Apply(id, flow.Echo[uint64])
	perform := stage.Execute
	perform(id)
	flow.Apply(id, stage.Execute)
	field := stage.Run
	field(id)
	table[0](id)
}
