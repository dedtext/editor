-- A UART transmitter with a baud generator, a small package and a testbench.
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;

package uart_pkg is
  constant DATA_BITS : natural := 8;
  type tx_state_t is (IDLE, START_BIT, DATA, STOP_BIT);

  function parity(data : std_logic_vector) return std_logic;
  procedure wait_cycles(signal clk : in std_logic; n : in positive);
end package uart_pkg;

package body uart_pkg is
  function parity(data : std_logic_vector) return std_logic is
    variable p : std_logic := '0';
  begin
    for i in data'range loop
      p := p xor data(i);
    end loop;
    return p;
  end function parity;

  procedure wait_cycles(signal clk : in std_logic; n : in positive) is
  begin
    for i in 1 to n loop
      wait until rising_edge(clk);
    end loop;
  end procedure;
end package body uart_pkg;

library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
use work.uart_pkg.all;

entity uart_tx is
  generic (
    CLK_HZ  : positive := 50_000_000;
    BAUD    : positive := 115_200
  );
  port (
    clk     : in  std_logic;
    rst     : in  std_logic;
    start   : in  std_logic;
    data_in : in  std_logic_vector(DATA_BITS - 1 downto 0);
    tx      : out std_logic;
    busy    : out std_logic
  );
end entity uart_tx;

architecture rtl of uart_tx is
  constant DIVISOR : natural := CLK_HZ / BAUD;
  signal state     : tx_state_t := IDLE;
  signal baud_cnt  : unsigned(15 downto 0) := (others => '0');
  signal bit_idx   : integer range 0 to DATA_BITS - 1 := 0;
  signal shreg     : std_logic_vector(DATA_BITS - 1 downto 0);
  signal tick      : std_logic;
  /* The tick is high for one clock in each bit period, and the counter
     restarts whenever a frame starts so that the first bit is whole. */
begin
  baud : process (clk) is
  begin
    if rising_edge(clk) then
      if rst = '1' or (state = IDLE and start = '1') then
        baud_cnt <= (others => '0');
        tick     <= '0';
      elsif baud_cnt = to_unsigned(DIVISOR - 1, baud_cnt'length) then
        baud_cnt <= (others => '0');
        tick     <= '1';
      else
        baud_cnt <= baud_cnt + 1;
        tick     <= '0';
      end if;
    end if;
  end process baud;

  fsm : process (clk)
  begin
    if rising_edge(clk) then
      if rst = '1' then
        state <= IDLE;
        tx    <= '1';
      else
        case state is
          when IDLE =>
            tx <= '1';
            if start = '1' then
              shreg <= data_in;
              state <= START_BIT;
            end if;
          when START_BIT =>
            tx <= '0';
            if tick = '1' then
              bit_idx <= 0;
              state   <= DATA;
            end if;
          when DATA =>
            tx <= shreg(bit_idx);
            if tick = '1' then
              if bit_idx = DATA_BITS - 1 then
                state <= STOP_BIT;
              else
                bit_idx <= bit_idx + 1;
              end if;
            end if;
          when STOP_BIT =>
            tx <= '1';
            if tick = '1' then
              state <= IDLE;
            end if;
          when others =>
            state <= IDLE;
        end case;
      end if;
    end if;
  end process fsm;

  busy <= '0' when state = IDLE else '1';
end architecture rtl;

library ieee;
use ieee.std_logic_1164.all;
use std.textio.all;
use work.uart_pkg.all;

entity uart_tx_tb is
end entity;

architecture sim of uart_tx_tb is
  signal clk   : std_logic := '0';
  signal rst   : std_logic := '1';
  signal start : std_logic := '0';
  signal data  : std_logic_vector(7 downto 0) := x"00";
  signal tx    : std_logic;
  signal busy  : std_logic;
  constant PERIOD : time := 20 ns;
begin
  clk <= not clk after PERIOD / 2;

  dut : entity work.uart_tx
    generic map (CLK_HZ => 1_000_000, BAUD => 100_000)
    port map (clk => clk, rst => rst, start => start, data_in => data, tx => tx, busy => busy);

  stimulus : process
    variable l : line;
  begin
    wait_cycles(clk, 4);
    rst  <= '0';
    data <= b"1010_0101";
    start <= '1';
    wait until rising_edge(clk);
    start <= '0';
    wait until busy = '0';
    write(l, string'("sent "));
    hwrite(l, data);
    writeline(output, l);
    assert parity(data) = '0' report "odd parity on " & to_hstring(data) severity warning;
    assert false report "done" severity note;
    wait;
  end process;
end architecture sim;
