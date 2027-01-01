package main

import "fmt"

func main() {
	s := Series{Label: "cpu", Base: 100}
	nums := []int{4, 8, 15, 16, 23}
	total := SumSlice(nums)
	fmt.Println(NormalizeLabel("  " + s.Label + "  "))
	fmt.Println(s.Adjusted(total))
}
