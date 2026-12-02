// A small pipelined multiply-accumulate unit with a FIFO in front of it and a testbench.
`timescale 1ns / 1ps
`default_nettype none

`define WIDTH 16
`ifndef DEPTH
`define DEPTH 8
`endif

package mac_pkg;
  typedef enum logic [1:0] {IDLE, LOAD, RUN, DONE} state_t;

  typedef struct packed {
    logic [`WIDTH-1:0] a;
    logic [`WIDTH-1:0] b;
  } operands_t;

  localparam int unsigned ACC_WIDTH = 2 * `WIDTH + 4;

  function automatic logic [ACC_WIDTH-1:0] widen(input logic [`WIDTH-1:0] x);
    return {{(ACC_WIDTH - `WIDTH){x[`WIDTH-1]}}, x};
  endfunction
endpackage : mac_pkg

/* The FIFO holds `DEPTH operand pairs, and its count is one bit wider than its
   pointers so that a full FIFO and an empty one differ. */
module fifo #(
  parameter int WIDTH = 32,
  parameter int DEPTH = 8
) (
  input  wire              clk,
  input  wire              rst_n,
  input  wire              push,
  input  wire              pop,
  input  wire  [WIDTH-1:0] din,
  output logic [WIDTH-1:0] dout,
  output logic             full,
  output logic             empty
);
  localparam int AW = $clog2(DEPTH);

  logic [WIDTH-1:0] mem [DEPTH];
  logic [AW-1:0] wr_ptr, rd_ptr;
  logic [AW:0] count;

  assign full  = (count == DEPTH[AW:0]);
  assign empty = (count == '0);
  assign dout  = mem[rd_ptr];

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      wr_ptr <= '0;
      rd_ptr <= '0;
      count  <= '0;
    end else begin
      if (push && !full) begin
        mem[wr_ptr] <= din;
        wr_ptr <= wr_ptr + 1'b1;
      end
      if (pop && !empty) rd_ptr <= rd_ptr + 1'b1;
      case ({push && !full, pop && !empty})
        2'b10:   count <= count + 1'b1;
        2'b01:   count <= count - 1'b1;
        default: count <= count;
      endcase
    end
  end

  // synthesis translate_off
  always @(posedge clk) begin
    if (push && full) $warning("push to a full FIFO at %0t", $time);
  end
  // synthesis translate_on
endmodule

module mac
  import mac_pkg::*;
(
  input  wire                  clk,
  input  wire                  rst_n,
  input  wire                  start,
  input  operands_t            ops,
  input  wire                  valid,
  output logic [ACC_WIDTH-1:0] acc,
  output logic                 busy
);
  state_t state, next;
  (* keep = "true" *) logic [2*`WIDTH-1:0] product;
  logic [3:0] beats;

  always_comb begin
    next = state;
    unique case (state)
      IDLE: if (start) next = LOAD;
      LOAD: next = RUN;
      RUN:  if (beats == 4'hF) next = DONE;
      DONE: next = IDLE;
    endcase
  end

  always_ff @(posedge clk) begin
    if (!rst_n) begin
      state   <= IDLE;
      acc     <= '0;
      beats   <= 4'd0;
      product <= 32'h0000_0000;
    end else begin
      state <= next;
      if (state == RUN && valid) begin
        product <= $signed(ops.a) * $signed(ops.b);
        acc     <= acc + widen(product[`WIDTH-1:0]);
        beats   <= beats + 1;
      end
    end
  end

  assign busy = state inside {LOAD, RUN};

  property done_after_run;
    @(posedge clk) disable iff (!rst_n) (state == RUN && beats == 4'hF) |=> state == DONE;
  endproperty
  assert property (done_after_run) else $error("the MAC skipped DONE");
endmodule

module tb;
  logic clk = 1'b0;
  logic rst_n;
  mac_pkg::operands_t ops;
  logic valid, start, busy;
  logic [mac_pkg::ACC_WIDTH-1:0] acc;

  always #5 clk = ~clk;

  mac dut (
    .clk  (clk),
    .rst_n(rst_n),
    .start(start),
    .ops  (ops),
    .valid(valid),
    .acc  (acc),
    .busy (busy)
  );

  task automatic drive(input int a, input int b);
    @(negedge clk);
    ops.a = a[`WIDTH-1:0];
    ops.b = b[`WIDTH-1:0];
    valid = 1'b1;
  endtask

  initial begin
    $dumpfile("tb.vcd");
    $dumpvars(0, tb);
    rst_n = 1'b0;
    {start, valid} = 2'b00;
    repeat (2) @(posedge clk);
    rst_n = 1'b1;
    start = 1'b1;
    for (int i = 0; i < 16; i++) drive(i, -i);
    wait (!busy);
    $display("acc = %h (%0d)", acc, $signed(acc));
    #100 $finish;
  end
endmodule

`default_nettype wire
